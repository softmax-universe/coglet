#if os(macOS)
import Darwin
import Foundation
import MCPHostCore
import MCPHostPlatform
import Security

/// App-only startup control on an inherited duplex fd 0. EOF or any bytes
/// after the one launch frame revoke custody.
final class MCPAppControl {
    private let peer: [UInt32]
    private let team: String
    private var pendingSnapshot: [UInt8] = []
    private var snapshotOffset = 0

    // Only helper -> app bytes are added. App -> helper traffic after the
    // launch frame remains forbidden by the independent parent watchdog.
    func publish(_ snapshot: MCPAccountSnapshot?) throws {
        guard isAlive() else { throw MCPFailure("unavailable") }
        if pendingSnapshot.isEmpty, let snapshot {
            pendingSnapshot = try snapshot.frame()
            snapshotOffset = 0
        }
        guard !pendingSnapshot.isEmpty else { return }
        let count = pendingSnapshot.withUnsafeBytes {
            send(0, $0.baseAddress!.advanced(by: snapshotOffset), $0.count - snapshotOffset, 0)
        }
        if count < 0 {
            guard errno == EAGAIN || errno == EINTR else { throw MCPFailure("unavailable") }
            return
        }
        guard count > 0 else { throw MCPFailure("unavailable") }
        snapshotOffset += count
        if snapshotOffset == pendingSnapshot.count { pendingSnapshot.removeAll(keepingCapacity: true) }
    }

    init() throws {
        var uid: uid_t = 0, gid: gid_t = 0
        guard getpeereid(0, &uid, &gid) == 0, uid == getuid(),
              fcntl(0, F_SETFD, FD_CLOEXEC) == 0, fcntl(0, F_SETFL, O_NONBLOCK) == 0 else { throw MCPFailure("unauthenticated") }

        let audit = try Self.audit()
        let pid = Int32(bitPattern: audit[5])
        guard pid > 1, pid == getppid(), mcp_peer_owns_socket(0, pid) == 1 else {
            throw MCPFailure("unauthenticated")
        }
        var own: SecCode?, ownStatic: SecStaticCode?, details: CFDictionary?
        guard SecCodeCopySelf([], &own) == errSecSuccess, let own,
              SecCodeCopyStaticCode(own, [], &ownStatic) == errSecSuccess, let ownStatic,
              SecCodeCopySigningInformation(ownStatic, SecCSFlags(rawValue: kSecCSSigningInformation), &details) == errSecSuccess,
              let info = details as? [String: Any], let team = info[kSecCodeInfoTeamIdentifier as String] as? String,
              team.range(of: #"^[A-Z0-9]{10}$"#, options: .regularExpression) != nil else {
            throw MCPFailure("unauthenticated")
        }
        try MCPSignaturePolicy.validate(code: ownStatic, role: .helper)
        let appCode = try Self.check(audit: audit, team: team, identifier: "com.softmax.app")
        _ = try Self.check(code: own, team: team, identifier: "SoftmaxMCPHost")
        var appStatic: SecStaticCode?
        guard SecCodeCopyStaticCode(appCode, [], &appStatic) == errSecSuccess, let appStatic else {
            throw MCPFailure("unauthenticated")
        }
        try MCPSignaturePolicy.validate(code: appStatic, role: .app)
        self.peer = audit; self.team = team
    }

    private static func audit() throws -> [UInt32] {
        var words = [UInt32](repeating: 0, count: 8)
        var size: socklen_t = 32
        let status = words.withUnsafeMutableBytes { getsockopt(0, SOL_LOCAL, LOCAL_PEERTOKEN, $0.baseAddress, &size) }
        guard status == 0, size == 32 else { throw MCPFailure("unauthenticated") }
        return words
    }

    private static func check(audit: [UInt32], team: String, identifier: String) throws -> SecCode {
        let data = audit.withUnsafeBytes { Data($0) }
        var code: SecCode?
        guard SecCodeCopyGuestWithAttributes(nil, [kSecGuestAttributeAudit as String: data] as CFDictionary, [], &code) == errSecSuccess,
              let code else { throw MCPFailure("unauthenticated") }
        return try check(code: code, team: team, identifier: identifier)
    }

    private static func check(code: SecCode, team: String, identifier: String) throws -> SecCode {
        let expression = "anchor apple generic and certificate leaf[subject.OU] = \"\(team)\" and identifier \"\(identifier)\""
        var requirement: SecRequirement?
        guard SecRequirementCreateWithString(expression as CFString, [], &requirement) == errSecSuccess,
              let requirement, SecCodeCheckValidity(code, [], requirement) == errSecSuccess else {
            throw MCPFailure("unauthenticated")
        }
        return code
    }

    func configuration(startup: inout MCPStartupDiagnostics) throws -> HostConfiguration {
        let until = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + 5_000_000_000
        func receive(_ count: Int) throws -> [UInt8] {
            var bytes = [UInt8](repeating: 0, count: count)
            var offset = 0
            while offset < count {
                guard clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < until else { throw MCPFailure("deadline_exceeded") }
                let next = bytes.withUnsafeMutableBytes { recv(0, $0.baseAddress!.advanced(by: offset), count - offset, 0) }
                if next > 0 { offset += next; continue }
                guard next < 0, errno == EAGAIN || errno == EINTR else { throw MCPFailure("unavailable") }
                var descriptor = pollfd(fd: 0, events: Int16(POLLIN), revents: 0)
                _ = poll(&descriptor, 1, 10)
            }
            return bytes
        }
        let length = try receive(4).reduce(0) { ($0 << 8) | Int($1) }
        guard (1...1_048_576).contains(length) else { throw MCPFailure("invalid_argument") }
        let payload = try receive(length)
        let config = try JSONDecoder().decode(HostConfiguration.self, from: Data(payload))
        let now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        guard config.teamID == team, config.runtimeUID == getuid(), config.runtimeSigningIdentifier == "cogletd",
              let deadline = config.approvalDeadlineNS, deadline > now, deadline - now <= 300_000_000_000,
              config.installedLedger != nil, !config.newIdentity else {
            throw MCPFailure("permission_denied")
        }
        // Keep the original cutoff armed across synchronous seal verification.
        mcp_parent_watchdog_arm(deadline)
        startup.enter(.deploymentAuthorization)
        try MCPAppInventoryPolicy.validate(pins: config.pins, local: config.localServers,
            secretLocalIDs: config.localSecretServers ?? [], managed: config.managedServers,
            leaseEndpoint: config.leaseEndpoint, keychainService: config.keychainService,
            keychainAccount: config.keychainAccount, authorizeManaged: {
                _ = try authorizeCredentialDeployment(config: config, resources: MCPBundleResources.current())
            })
        startup.enter(.configuration)
        // No further reads consume app control bytes; recheck custody after
        // deployment verification without extending the original cutoff.
        let pid = Int32(bitPattern: peer[5])
        guard getppid() == pid, mcp_peer_owns_socket(0, pid) == 1, try Self.audit() == peer else {
            throw MCPFailure("unauthenticated")
        }
        guard isAlive() else { throw MCPFailure("unavailable") }
        return config
    }

    func isAlive() -> Bool {
        guard mcp_parent_watchdog_cancelled() == 0 else { return false }
        var byte: UInt8 = 0
        let got = recv(0, &byte, 1, MSG_PEEK)
        return got < 0 && (errno == EAGAIN || errno == EINTR)
    }

    func ready(token: [UInt8], pin: String) throws {
        let packet = token + Array(pin.utf8)
        guard packet.count == 96, isAlive() else { throw MCPFailure("unavailable") }
        var yes: Int32 = 1
        guard setsockopt(0, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size)) == 0,
              packet.withUnsafeBytes({ send(0, $0.baseAddress, $0.count, 0) }) == packet.count else {
            throw MCPFailure("unavailable")
        }
    }
}
#endif

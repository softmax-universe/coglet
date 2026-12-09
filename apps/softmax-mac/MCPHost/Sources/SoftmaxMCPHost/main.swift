import Foundation
import MCPHostCore
import MCPHostPlatform
#if canImport(AppKit)
import AppKit
import Security
import Darwin
import CogletSurface
import CogletTypes

struct HostConfiguration: Decodable {
    struct Grant: Decodable { let operations: [String]; let expires: UInt64 }

    let identity: String
    let owner: String
    let runtimeUID: UInt32
    let teamID: String
    let runtimeSigningIdentifier: String
    let runDirectory: String
    let ledgerDirectory: String
    let newIdentity: Bool
    let installedLedger: MCPInstalledLedgerIdentity?
    let approvalDeadlineNS: UInt64?
    let grants: Grant
    let pins: [MCPToolPin]
    let localServers: [LocalServerConfiguration]
    let localSecretServers: [String]?
    let managedServers: [MCPManagedServerSelection]
    let leaseEndpoint: URL?
    let keychainService: String?
    let keychainAccount: String?
}

/// SDK protocol begins only AFTER OS identity and the 32-byte session token
/// have both been verified. Unauthenticated peers receive no hello/capabilities.
final class AuthenticatedListener {
    let path: String
    private let directory: String
    private let token: [UInt8]
    private let uid: uid_t
    private let requirement: SecRequirement
    private var fd: Int32 = -1
    private var pending: (descriptor: Int32, auditToken: [UInt32], handshake: MCPBearerHandshake)?
    init(config: HostConfiguration, appControl: Bool = false) throws {
        directory = config.runDirectory; path = directory + "/mcp.sock"; uid = config.runtimeUID
        guard config.teamID.range(of: #"^[A-Z0-9]{10}$"#, options: .regularExpression) != nil,
              config.runtimeSigningIdentifier.range(of: #"^[A-Za-z0-9.-]{1,128}$"#, options: .regularExpression) != nil else { throw MCPFailure("invalid_argument") }
        var req: SecRequirement?
        let expression = "anchor apple generic and certificate leaf[subject.OU] = \"\(config.teamID)\" and identifier \"\(config.runtimeSigningIdentifier)\""
        guard SecRequirementCreateWithString(expression as CFString, [], &req) == errSecSuccess, let req else { throw MCPFailure("unauthenticated") }
        requirement = req
        var bytes = [UInt8](repeating: 0, count: 32)
        guard SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess else { throw MCPFailure("unavailable") }
        token = bytes
        var parent = stat()
        let parentPath = URL(fileURLWithPath: directory).deletingLastPathComponent().path
        guard lstat(parentPath, &parent) == 0, parent.st_uid == getuid(), parent.st_mode & 0o077 == 0,
              parent.st_mode & S_IFMT == S_IFDIR, mkdir(directory, 0o700) == 0 else { throw MCPFailure("permission_denied") }
        do {
            if !appControl {
                let tokenFD = open(directory + "/mcp.token", O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC | O_NOFOLLOW, 0o600)
                guard tokenFD >= 0 else { throw MCPFailure("unavailable") }
                let written = bytes.withUnsafeBytes { write(tokenFD, $0.baseAddress, $0.count) }; _ = close(tokenFD)
                guard written == bytes.count else { throw MCPFailure("unavailable") }
            }
            fd = socket(AF_UNIX, SOCK_STREAM, 0)
            guard fd >= 0, fcntl(fd, F_SETFL, O_NONBLOCK) == 0, fcntl(fd, F_SETFD, FD_CLOEXEC) == 0 else { throw MCPFailure("unavailable") }
            var address = sockaddr_un(); address.sun_family = sa_family_t(AF_UNIX)
            let pathBytes = Array(path.utf8) + [0]
            guard pathBytes.count <= MemoryLayout.size(ofValue: address.sun_path) else { throw MCPFailure("invalid_argument") }
            withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: pathBytes) }
            let bound = withUnsafePointer(to: &address) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }
            guard bound == 0, chmod(path, 0o600) == 0, listen(fd, 1) == 0 else { throw MCPFailure("unavailable") }
        } catch { cleanup(); throw error }
    }
    func ready(_ appControl: MCPAppControl, pin: String) throws {
        try appControl.ready(token: token, pin: pin)
    }
    private func cleanup() { if fd >= 0 { _ = Darwin.close(fd); fd = -1 }; _ = unlink(path); _ = unlink(directory + "/mcp.token"); _ = rmdir(directory) }
    deinit { if let pending { _ = Darwin.close(pending.descriptor) }; cleanup() }
    private func readAuditToken(_ descriptor: Int32) throws -> [UInt32] {
        var audit = [UInt32](repeating: 0, count: 8)
        let expectedSize = socklen_t(audit.count * MemoryLayout<UInt32>.size)
        var size = expectedSize
        let got = audit.withUnsafeMutableBytes {
            getsockopt(descriptor, SOL_LOCAL, LOCAL_PEERTOKEN, $0.baseAddress, &size)
        }
        guard got == 0, size == expectedSize else { throw MCPFailure("unauthenticated") }
        return audit
    }

    private func verifySocketPeer(_ descriptor: Int32, auditToken: [UInt32]) throws {
        // Darwin's audit token contains the PID at word 5. LOCAL_PEERTOKEN can
        // resolve a stale PID to a different process. Require that process to
        // hold the exact opposite endpoint, then compare the full token again.
        let pid = Int32(bitPattern: auditToken[5])
        guard mcp_peer_owns_socket(descriptor, pid) == 1,
              try readAuditToken(descriptor) == auditToken else { throw MCPFailure("unauthenticated") }
    }

    func accept() throws -> SurfaceSocketTransport? {
        if let pending {
            do {
                guard try pending.handshake.poll(descriptor: pending.descriptor, now: ProcessInfo.processInfo.systemUptime) else { return nil }
                try verifySocketPeer(pending.descriptor, auditToken: pending.auditToken)
                self.pending = nil
                return try SurfaceSocketTransport(authenticatedDescriptor: pending.descriptor, runtimeUID: uid, contractProfile: .surface02)
            } catch { self.pending = nil; _ = Darwin.close(pending.descriptor); throw error }
        }
        let peer = Darwin.accept(fd, nil, nil)
        if peer < 0 { if errno == EAGAIN || errno == EINTR { return nil }; throw MCPFailure("unavailable") }
        do {
            guard fcntl(peer, F_SETFD, FD_CLOEXEC) == 0,
                  fcntl(peer, F_SETFL, O_NONBLOCK) == 0 else { throw MCPFailure("unavailable") }
            var peerUID: uid_t = 0, gid: gid_t = 0
            guard getpeereid(peer, &peerUID, &gid) == 0, peerUID == uid else { throw MCPFailure("unauthenticated") }
            let audit = try readAuditToken(peer)
            let auditData = audit.withUnsafeBytes { Data($0) }
            var code: SecCode?
            guard SecCodeCopyGuestWithAttributes(nil, [kSecGuestAttributeAudit as String: auditData] as CFDictionary, [], &code) == errSecSuccess,
                  let code, SecCodeCheckValidity(code, [], requirement) == errSecSuccess else { throw MCPFailure("unauthenticated") }
            var peerStatic: SecStaticCode?
            guard SecCodeCopyStaticCode(code, [], &peerStatic) == errSecSuccess, let peerStatic else { throw MCPFailure("unauthenticated") }
            try MCPSignaturePolicy.validate(code: peerStatic, role: .runtime)
            try verifySocketPeer(peer, auditToken: audit)
            pending = (peer, audit, try MCPBearerHandshake(token: token, now: ProcessInfo.processInfo.systemUptime))
            return nil
        } catch { _ = Darwin.close(peer); throw error }
    }
}

func keychainToken(service: String, account: String, startup: MCPStartupDiagnostics) throws -> String {
    let query: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
        kSecAttrAccount as String: account, kSecReturnData as String: true, kSecMatchLimit as String: kSecMatchLimitOne,
        kSecUseAuthenticationUI as String: kSecUseAuthenticationUIFail]
    var result: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &result)
    if status != errSecSuccess {
        startup.emit(.keychainRefused, status: status)
    }
    guard status == errSecSuccess,
          let data = result as? Data, let token = String(data: data, encoding: .utf8), !token.isEmpty else { throw MCPFailure("unavailable", "lease authentication unavailable") }
    return token
}


@MainActor
func run() throws {
    var startup = MCPStartupDiagnostics(stage: .parentWatchdog)
    var startupReady = false
    defer { if !startupReady { startup.emit(.failed) } }
    startup.emit(.entered)
    let arguments = CommandLine.arguments
    let appOwned = arguments.count == 2 && arguments[1] == "--app-control"
    if appOwned {
        guard mcp_parent_watchdog_start(STDIN_FILENO) == 0 else { throw MCPFailure("unavailable") }
    }
    // This is a dedicated stdio/surface host, not a general app process. Drop
    // inherited legacy Mach registered capabilities permanently before creating
    // backends. Spawn additionally refuses a later nonempty table.
    startup.enter(.machIsolation)
    guard mcp_host_drop_registered_ports() == 0 else { throw MCPFailure("permission_denied") }
    startup.enter(.parentAuthentication)
    let appControl = appOwned ? try MCPAppControl() : nil
    let parentLifeline: MCPParentLifeline?
    let config: HostConfiguration
    startup.enter(.configuration)
    if let appControl {
        parentLifeline = nil
        config = try appControl.configuration(startup: &startup)
    } else {
        guard arguments.count == 2 || (arguments.count == 3 && arguments[2] == "--parent-lifeline") else {
            throw MCPFailure("invalid_argument", "usage: SoftmaxMCPHost PRIVATE_CONFIG.json [--parent-lifeline]")
        }
        parentLifeline = arguments.count == 3 ? try MCPParentLifeline(descriptor: STDIN_FILENO) : nil
        guard parentLifeline?.isAlive() != false else { throw MCPFailure("unavailable") }
        let configURL = URL(fileURLWithPath: arguments[1])
        var info = stat()
        guard lstat(configURL.path, &info) == 0, info.st_uid == getuid(), info.st_mode & 0o777 == 0o600,
              info.st_mode & S_IFMT == S_IFREG, info.st_size <= 1_048_576 else { throw MCPFailure("permission_denied") }
        config = try JSONDecoder().decode(HostConfiguration.self, from: Data(contentsOf: configURL))
        guard config.approvalDeadlineNS == nil else { throw MCPFailure("permission_denied") }
    }
    func ownerLive() -> Bool {
        parentLifeline?.isAlive() != false && appControl?.isAlive() != false &&
            (config.approvalDeadlineNS.map { clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < $0 } ?? true)
    }
    func requireParent() throws {
        guard ownerLive() else { throw MCPFailure("unavailable", "MCP owner or approval expired") }
    }
    try requireParent()
    // Private config and byte hashes do not make an executable immutable.
    // Enforce root-controlled physical paths before leasing any credentials.
    startup.enter(.localInventory)
    try LocalInventoryTrust.validate(config.localServers)
    // Resolve from the loaded image, never the caller's argv[0]. A private
    // launch file alone cannot select a Keychain item or credential endpoint.
    startup.enter(.bundleResources)
    let resources = try MCPBundleResources.current()
    var authorizedDeployment: MCPDeploymentAuthority.Authorized?
    let scrubber = SecretScrubber()
    // Resolve potentially blocking Security.framework IPC before protocol/control
    // processing starts. Authentication closures under cancellation admission are
    // now strictly in-memory reads, not keychain operations.
    let nodeCredential: String?
    if !(config.localSecretServers ?? []).isEmpty || !config.managedServers.isEmpty {
        nodeCredential = try MCPDeploymentAuthority.loadCredential(authorize: {
            startup.enter(.deploymentAuthorization)
            authorizedDeployment = try authorizeCredentialDeployment(config: config, resources: resources)
        }, load: {
            guard let approved = authorizedDeployment else { throw MCPFailure("permission_denied") }
            startup.enter(.nodeCredential)
            return try keychainToken(service: approved.keychainService, account: approved.keychainAccount, startup: startup)
        })
        scrubber.register([nodeCredential!])
    } else { nodeCredential = nil }
    try requireParent()
    startup.enter(.backendConfiguration)
    let policy = try MCPPolicy(pins: authorizedDeployment?.pins ?? config.pins, scrubber: scrubber)
    let supervisor = LocalStdioSupervisor(scrub: { scrubber.text($0) })
    var localProvider: (any LocalSecretLeaseProvider)?
    if !(config.localSecretServers ?? []).isEmpty {
        guard let endpoint = authorizedDeployment?.leaseEndpoint, let credential = nodeCredential else { throw MCPFailure("invalid_argument") }
        localProvider = HubLocalSecretLeaseProvider(endpoint: endpoint, transport: BoundedMCPHTTP(), scrubber: scrubber) { credential }
    }
    var servers: [any MCPServerBackend] = (authorizedDeployment?.localServers ?? config.localServers).map {
        LocalMCPBackend(configuration: $0, supervisor: supervisor, secrets: (config.localSecretServers ?? []).contains($0.id) ? localProvider : nil, scrubber: scrubber)
    }
    if !config.managedServers.isEmpty {
        guard let endpoint = authorizedDeployment?.leaseEndpoint, let credential = nodeCredential else { throw MCPFailure("invalid_argument") }
        let provider = HubComposioLeaseProvider(endpoint: endpoint, transport: BoundedMCPHTTP(), scrubber: scrubber) { credential }
        servers += (authorizedDeployment?.managedServers ?? []).map { ComposioMCPBackend(id: $0.id, allowedHosts: Set($0.allowedHosts), provider: provider, transport: BoundedMCPHTTP(), scrubber: scrubber) }
    }
    let confirmation = MCPNativeConfirmation()
    let clock: @Sendable () -> UInt64
    let expires: UInt64
    if let deadline = config.approvalDeadlineNS {
        let origin = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        guard deadline > origin else { throw MCPFailure("deadline_exceeded") }
        clock = { (clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - origin) / 1000 }
        expires = min(config.grants.expires, (deadline - origin) / 1000)
    } else {
        let origin = DispatchTime.now().uptimeNanoseconds
        clock = { (DispatchTime.now().uptimeNanoseconds - origin) / 1000 }
        expires = config.grants.expires
    }
    let backend = try MCPAdapterBackend(policy: policy, servers: servers, clock: clock) { try confirmation.request($0, timeout: $1, token: $2) }

    startup.enter(.catalog)
    let catalogURL = resources.appendingPathComponent("mcp.catalog.v1.json")
    let pinURL = resources.appendingPathComponent("mcp.catalog.v1.sha256")
    var catalogInfo = stat(), pinInfo = stat()
    guard lstat(catalogURL.path, &catalogInfo) == 0, catalogInfo.st_mode & S_IFMT == S_IFREG,
          lstat(pinURL.path, &pinInfo) == 0, pinInfo.st_mode & S_IFMT == S_IFREG else {
        throw MCPFailure("unavailable", "mcp catalog missing from Contents/Resources")
    }
    let catalogBytes = try Data(contentsOf: catalogURL)
    let pin = try String(contentsOf: pinURL, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
    let catalog = try TrustedExtensionCatalog(json: Array(catalogBytes), sha256: pin, contractProfile: .surface02)
    startup.enter(.ledger)
    let ledger: any SurfaceLedgerStore
    if let installed = config.installedLedger {
        guard !config.newIdentity else { throw MCPFailure("permission_denied", "installed history cannot be initialized again") }
        ledger = try MCPInstalledLedger(directory: URL(fileURLWithPath: config.ledgerDirectory), expected: installed)
    } else {
        // Existing explicit standalone diagnostics only; app provisioning always
        // supplies descriptor-checked installed history and never newIdentity.
        ledger = try FileSurfaceLedger(directory: URL(fileURLWithPath: config.ledgerDirectory), newIdentity: config.newIdentity)
    }
    startup.enter(.session)
    let session = try SurfaceSession(identity: config.identity, boundCoglets: [config.owner], operations: catalog.operations,
        store: ledger, backend: backend, contractProfile: .surface02, trustedCatalog: catalog,
        initialGrants: [.init(coglet: config.owner, operations: Set(config.grants.operations), resources: [], expires: expires)], clock: clock)
    defer { confirmation.stop(); confirmation.closeWindows(); backend.stop(owner: nil); supervisor.stopAll(); try? session.close() }
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    signal(SIGTERM, SIG_IGN); signal(SIGINT, SIG_IGN)
    var stopping = false
    let term = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
    let interrupt = DispatchSource.makeSignalSource(signal: SIGINT, queue: .main)
    var termRegistered = false, interruptRegistered = false
    term.setRegistrationHandler { termRegistered = true }
    interrupt.setRegistrationHandler { interruptRegistered = true }
    term.setEventHandler { stopping = true }; interrupt.setEventHandler { stopping = true }; term.resume(); interrupt.resume()
    defer { term.cancel(); interrupt.cancel() }
    // resume() does not synchronously install a dispatch source. Drain the main
    // queue until both registrations acknowledge, before publishing any socket.
    startup.enter(.signalRegistration)
    let registrationDeadline = ProcessInfo.processInfo.systemUptime + 1
    while !termRegistered || !interruptRegistered {
        guard ProcessInfo.processInfo.systemUptime < registrationDeadline else { throw MCPFailure("unavailable") }
        _ = RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.01))
    }
    guard !stopping else { return }
    // A visible socket is a lifecycle publication point. Establish termination
    // handling first, so an immediate owner stop cannot take the default signal
    // disposition and abandon the socket/token before Swift defers run.
    try requireParent()
    startup.enter(.listener)
    let listener = try AuthenticatedListener(config: config, appControl: appControl != nil)
    backend.refresh()
    try requireParent()
    startup.enter(.readiness)
    if let appControl { try listener.ready(appControl, pin: pin) }
    startupReady = true; startup.emit(.ready)
    var connection: SurfaceSocketTransport?
    var refreshed = ProcessInfo.processInfo.systemUptime
    var nextSnapshot = refreshed
    while !stopping && ownerLive() {
        _ = RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.01))
        // This helper owns its run loop rather than calling NSApplication.run().
        // RunLoop.run alone does not dispatch AppKit mouse/key/window events.
        // Bound each batch so event traffic cannot starve protocol controls.
        for _ in 0..<32 {
            guard let event = app.nextEvent(matching: .any, until: Date(), inMode: .default, dequeue: true) else { break }
            app.sendEvent(event)
        }
        app.updateWindows()
        if stopping || !ownerLive() { break }
        if let appControl, config.grants.operations.contains("mcp.accounts") {
            let now = ProcessInfo.processInfo.systemUptime
            if now >= nextSnapshot {
                try appControl.publish(backend.accountSnapshot())
                nextSnapshot = now + 1
            } else { try appControl.publish(nil) }
        }
        if connection == nil {
            do {
                connection = try listener.accept()
                if !ownerLive() { break }
                if connection != nil { try session.start() }
            }
            catch { continue } // Unauthenticated peers have no state to tear down.
        }
        guard let connection else { continue }
        do {
            let batchLive = try MCPControlBatch.drain(parent: parentLifeline) {
                guard ownerLive(), let frame = try connection.receive() else { return false }
                try session.receive(frame)
                return true
            }
            if !batchLive || !ownerLive() { break }
            try backend.reconcile(session, owner: config.owner); try session.tick()
            if !ownerLive() { break }
            for frame in session.drain() { try connection.enqueue(frame) }
            try MCPControlBatch.flush(connection)
        } catch { connection.close(); session.disconnect(); break }
        if ProcessInfo.processInfo.systemUptime - refreshed >= 30 { backend.refresh(); refreshed = ProcessInfo.processInfo.systemUptime }
    }
}

do { try run() }
catch {
    // Never stringify decoder/network/native errors: they can carry secret data.
    FileHandle.standardError.write(Data("SoftmaxMCPHost: startup or connection failed\n".utf8)); exit(1)
}
#else
FileHandle.standardError.write(Data("SoftmaxMCPHost requires macOS 14 or later\n".utf8))
exit(1)
#endif

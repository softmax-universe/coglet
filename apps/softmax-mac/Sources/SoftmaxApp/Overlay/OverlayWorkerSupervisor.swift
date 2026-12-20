import Foundation
#if SWIFT_PACKAGE
import OverlayWorkerSupport
#endif
import Darwin
import Security

@_silgen_name("proc_pid_rusage")
private func overlayProcUsage(_ pid: Int32, _ flavor: Int32, _ data: UnsafeMutableRawPointer) -> Int32

/// All blocking IPC and process waits run off the main actor. Each request gets a fresh VM;
/// a crashed/killed worker is never reused, and previously installed CALayers/Metal data are untouched.
public final class OverlayWorkerSupervisor: @unchecked Sendable {
    public enum Build: String, Sendable { case sketch, figure }
    private let queue = DispatchQueue(label: "com.softmax.overlay.supervisor", qos: .userInitiated)
    private let helper: URL
    private let resources: URL
    private let helperRequirement: String?
    private let parentRequirement: String?
    // Only the internal native-test initializer can isolate memory monitoring from
    // the competing wall watchdog. Production has no environment/wire override.
    private let testBuildBudgetNanoseconds: UInt64?
    private let lock = NSLock()
    private var active: Process?

    /// Production callers MUST supply signing requirements for both ends, including their Team ID.
    public init(helper: URL, resources: URL, helperRequirement: String, parentRequirement: String) {
        self.helper = helper; self.resources = resources
        self.helperRequirement = helperRequirement; self.parentRequirement = parentRequirement
        testBuildBudgetNanoseconds = nil
    }

    // Internal so the shipping application cannot select unsigned test mode via environment or wire.
    init(unsignedTestHelper: URL, resources: URL, testBuildBudgetNanoseconds: UInt64? = nil) {
        helper = unsignedTestHelper; self.resources = resources
        helperRequirement = nil; parentRequirement = nil
        self.testBuildBudgetNanoseconds = testBuildBudgetNanoseconds
    }

    public static func bundled() throws -> OverlayWorkerSupervisor {
        var code: SecCode?
        var info: CFDictionary?
        var staticCode: SecStaticCode?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code,
              SecCodeCopyStaticCode(code, [], &staticCode) == errSecSuccess, let staticCode,
              SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == errSecSuccess,
              let info, let team = (info as NSDictionary)[kSecCodeInfoTeamIdentifier] as? String,
              team.range(of: "^[A-Z0-9]{10}$", options: .regularExpression) != nil else {
            throw OverlayWorkerFailure.permissionDenied
        }
        let contents = Bundle.main.bundleURL.appendingPathComponent("Contents")
        let anchor = "anchor apple generic and certificate leaf[subject.OU] = \"\(team)\""
        return OverlayWorkerSupervisor(helper: contents.appendingPathComponent("Helpers/SoftmaxOverlayWorker"),
            resources: contents.appendingPathComponent("Resources/Overlay"),
            helperRequirement: "identifier \"com.softmax.overlay-worker\" and " + anchor,
            parentRequirement: "identifier \"com.softmax.app\" and " + anchor)
    }

    public func cancel() {
        lock.lock(); let process = active; lock.unlock()
        if let process, process.isRunning { _ = kill(process.processIdentifier, SIGKILL) }
    }

    public func build(_ kind: Build, input: String) async throws -> Data {
        guard input.utf8.count <= (kind == .sketch ? 32_768 : OverlayWorkerProtocol.maxInput),
              !input.isEmpty else { throw OverlayWorkerFailure.invalidArgument }
        return try await withCheckedThrowingContinuation { continuation in
            queue.async {
                do { continuation.resume(returning: try self.perform(kind, input: input)) }
                catch { continuation.resume(throwing: error) }
            }
        }
    }

    private final class GuardState: @unchecked Sendable {
        let lock = NSLock()
        var failure: OverlayWorkerFailure?
        var start = DispatchTime.now().uptimeNanoseconds
        var budget: UInt64 = 5_000_000_000 // startup is not guest build time
        var limit: UInt64 = 256 * 1024 * 1024
        var fd: Int32 = -1
        var finished = false
    }

    private func perform(_ kind: Build, input: String) throws -> Data {
        let root = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Softmax/run", isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true,
                                               attributes: [.posixPermissions: 0o700])
        var metadata = stat()
        guard lstat(root.path, &metadata) == 0, metadata.st_uid == geteuid(),
              metadata.st_mode & S_IFMT == S_IFDIR, metadata.st_mode & 0o077 == 0 else {
            throw OverlayWorkerFailure.permissionDenied
        }
        // Keep below Darwin's 104-byte sun_path, including on CI runner home paths.
        let directory = root.appendingPathComponent("ov-" + String(UUID().uuidString.prefix(12)))
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                               attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: directory) }
        let path = directory.appendingPathComponent("worker.sock").path
        let server = socket(AF_UNIX, SOCK_STREAM, 0)
        guard server >= 0 else { throw OverlayWorkerFailure.unavailable }
        OverlayWorkerProtocol.configure(server)
        defer { close(server) }
        guard try OverlayWorkerProtocol.withAddress(path, { Darwin.bind(server, $0, $1) }) == 0,
              chmod(path, 0o600) == 0, listen(server, 1) == 0 else { throw OverlayWorkerFailure.unavailable }
        _ = fcntl(server, F_SETFL, O_NONBLOCK)
        var token = [UInt8](repeating: 0, count: 32)
        guard SecRandomCopyBytes(kSecRandomDefault, token.count, &token) == errSecSuccess else {
            throw OverlayWorkerFailure.unavailable
        }
        let pipe = Pipe()
        let process = Process()
        process.executableURL = helper
        process.arguments = [path, resources.path, String(getpid()), parentRequirement ?? "unsigned-native-test"]
        process.environment = ["PATH": "/usr/bin:/bin", "HOME": "/var/empty", "TMPDIR": "/var/empty"]
        process.standardInput = pipe
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        lock.lock(); active = process; lock.unlock()
        defer {
            if process.isRunning { _ = kill(process.processIdentifier, SIGKILL) }
            process.waitUntilExit()
            lock.lock(); active = nil; lock.unlock()
        }
        try pipe.fileHandleForWriting.write(contentsOf: Data(token))
        try pipe.fileHandleForWriting.close()
        let guardState = GuardState()
        let watchdog = DispatchSource.makeTimerSource(queue: DispatchQueue.global(qos: .userInteractive))
        watchdog.schedule(deadline: .now(), repeating: .milliseconds(1), leeway: .nanoseconds(0))
        watchdog.setEventHandler {
            guardState.lock.lock(); defer { guardState.lock.unlock() }
            guard !guardState.finished, guardState.failure == nil else { return }
            var usage = rusage_info_v4()
            let status = withUnsafeMutablePointer(to: &usage) {
                overlayProcUsage(process.processIdentifier, Int32(RUSAGE_INFO_V4), UnsafeMutableRawPointer($0))
            }
            if status == 0 && usage.ri_phys_footprint > guardState.limit {
                guardState.failure = .resourceExhausted
            } else if DispatchTime.now().uptimeNanoseconds - guardState.start >= guardState.budget {
                guardState.failure = .deadlineExceeded
            }
            if guardState.failure != nil {
                _ = kill(process.processIdentifier, SIGKILL)
                if guardState.fd >= 0 { _ = shutdown(guardState.fd, SHUT_RDWR) }
            }
        }
        watchdog.resume()
        defer {
            guardState.lock.lock(); guardState.finished = true; guardState.fd = -1; guardState.lock.unlock()
            watchdog.cancel()
        }
        var fd: Int32 = -1
        while fd < 0 {
            guardState.lock.lock(); let failure = guardState.failure; guardState.lock.unlock()
            if let failure { throw failure }
            guard process.isRunning else { throw OverlayWorkerFailure.unavailable }
            var pollFD = pollfd(fd: server, events: Int16(POLLIN), revents: 0)
            if poll(&pollFD, 1, 10) > 0 { fd = accept(server, nil, nil) }
        }
        defer {
            guardState.lock.lock(); guardState.finished = true; guardState.fd = -1; guardState.lock.unlock()
            close(fd)
        }
        // Darwin accept may inherit the listener's O_NONBLOCK. The authenticated framing
        // reader is blocking; only accept polling is nonblocking. The watchdog shuts this
        // descriptor down to interrupt a stalled peer.
        let acceptedFlags = fcntl(fd, F_GETFL)
        guard acceptedFlags >= 0, fcntl(fd, F_SETFL, acceptedFlags & ~O_NONBLOCK) == 0 else {
            throw OverlayWorkerFailure.unavailable
        }
        OverlayWorkerProtocol.configure(fd)
        guardState.lock.lock(); guardState.fd = fd; guardState.lock.unlock()
        do {
            try OverlayWorkerProtocol.authenticate(fd, expectedPID: process.processIdentifier, requirement: helperRequirement)
            let ready = try OverlayWorkerProtocol.receive(fd, cap: 32)
            try OverlayWorkerProtocol.authenticateToken(ready, expected: Data(token))
            // Monitoring must be available, and the entire isolated process (including
            // baseline JSC/framework allocations) must fit its build ceiling.
            var usage = rusage_info_v4()
            let usageStatus = withUnsafeMutablePointer(to: &usage) {
                overlayProcUsage(process.processIdentifier, Int32(RUSAGE_INFO_V4), UnsafeMutableRawPointer($0))
            }
            guard usageStatus == 0 else { throw OverlayWorkerFailure.unavailable }
            let footprintLimit: UInt64 = kind == .sketch ? 64 * 1024 * 1024 : 256 * 1024 * 1024
            guard usage.ri_phys_footprint <= footprintLimit else { throw OverlayWorkerFailure.resourceExhausted }
            let request = try JSONSerialization.data(withJSONObject: ["kind": kind.rawValue, "input": input])
            guardState.lock.lock()
            if let failure = guardState.failure {
                guardState.lock.unlock()
                throw failure
            }
            guardState.start = DispatchTime.now().uptimeNanoseconds
            guardState.budget = testBuildBudgetNanoseconds ?? (kind == .sketch ? 50_000_000 : 500_000_000)
            guardState.limit = footprintLimit
            guardState.lock.unlock()
            try OverlayWorkerProtocol.send(fd, data: request, cap: OverlayWorkerProtocol.maxRequest)
            let response = try OverlayWorkerProtocol.receive(fd, cap: kind == .sketch ? 1_048_576 : OverlayWorkerProtocol.maxResponse)
            guardState.lock.lock()
            // Delayed timer delivery cannot make a late response admissible.
            if guardState.failure == nil && DispatchTime.now().uptimeNanoseconds - guardState.start >= guardState.budget {
                guardState.failure = .deadlineExceeded
            }
            let failure = guardState.failure
            guardState.finished = true
            guardState.lock.unlock()
            if let failure { throw failure }
            return response
        } catch {
            guardState.lock.lock(); let failure = guardState.failure; guardState.lock.unlock()
            throw failure ?? (error as? OverlayWorkerFailure ?? .unavailable)
        }
    }
}

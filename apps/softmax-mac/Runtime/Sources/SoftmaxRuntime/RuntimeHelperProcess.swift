import Foundation
import Combine
import Darwin
import CogletSurface
import CogletTypes
import class SoftmaxAppSurface.AppSurfaceAdapter
import class SoftmaxAppSurface.AppSurfaceMailbox
import class SoftmaxAppSurface.AppSurfaceConnection
import struct SoftmaxAppSurface.AppSurfaceCapture
import struct SoftmaxAppSurface.AppSurfaceProvisioning
import struct SoftmaxAppSurface.FaceWorkProvisioning
import typealias SoftmaxAppSurface.AppSurfaceEventHandler
import class SoftmaxCore.BrowserSurfaceMailbox
import class SoftmaxCore.BrowserTaskLifetime
import enum SoftmaxCore.BrowserTaskCleanupStatus
import enum SoftmaxCore.BrowserSurfaceMailboxError

struct HostFailure: Swift.Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

/// S5a: the WAMR runtime executes ONLY in the bundled `Contents/Helpers/cogletd`
/// child. A process-fatal guest/runtime fault kills the helper, never the app.
/// The helper is spawned with a clean environment (no inherited secrets), a
/// 0700 working directory and serves the unchanged surface protocol on a 0600
/// Unix socket whose peer UID is kernel-authenticated on both ends.
final class RuntimeHelperProcess: @unchecked Sendable {
    let pid: pid_t
    private(set) var mcpControl: RuntimeMCPControl?
    private(set) var browserControl: RuntimeBrowserControl?
    private(set) var browserAdministrator: RuntimeBrowserAdministrator?
    private var source: DispatchSourceProcess?
    private var reaped = false
    private let lock = NSLock()
    static func executable() throws -> URL {
        #if COGLET_RUNTIME_TEST_HOOKS
        if let path = ProcessInfo.processInfo.environment["COGLET_RUNTIME_HELPER"] { return URL(fileURLWithPath: path) }
        #endif
        let bundled = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/cogletd")
        guard FileManager.default.isExecutableFile(atPath: bundled.path) else { throw HostFailure("Bundled runtime helper missing") }
        return bundled
    }
    /// Spawn with the inherited supervision lock as fd 3 (so an orphaned helper
    /// keeps the directory fenced) and the app control channel as fd 4. Other descriptors are closed.
    static func spawn(executable: URL, arguments: [String], root: URL, log: URL, lockFD: Int32?,
                      stdoutPipeWriteFD: Int32? = nil, closeFDs: [Int32] = [],
                      stdinFD: Int32? = nil, control: RuntimeControlPair? = nil,
                      relayControl: RuntimeControlPair? = nil,
                      browserControl: RuntimeControlPair? = nil,
                      browserSurface: RuntimeControlPair? = nil,
                      browserAdministrator: RuntimeControlPair? = nil,
                      browserBootstrapFD: Int32? = nil,
                      terminationSignal: Int32 = SIGTERM,
                      onExit: @escaping @Sendable (pid_t) -> Void) throws -> RuntimeHelperProcess {
        var stagedFDs: [Int32] = []
        defer { stagedFDs.forEach { _ = Darwin.close($0) } }
        func stage(_ fd: Int32) throws -> Int32 {
            let copy = fcntl(fd, F_DUPFD_CLOEXEC, 9)
            guard copy >= 0 else { throw HostFailure("Cannot stage helper descriptor (\(errno))") }
            stagedFDs.append(copy)
            return copy
        }
        // Keep the original flock's open description, but always remap from a
        // distinct fd so a CLOEXEC lock opened at fd 3 survives exec on Darwin.
        let lockSource = try lockFD.map { try stage($0) }
        guard control == nil || relayControl == nil else { throw HostFailure("Conflicting helper control channels") }
        let controlSource = try (control ?? relayControl).map { try stage($0.child) }
        let browserSource = try browserControl.map { try stage($0.child) }
        let surfaceSource = try browserSurface.map { try stage($0.child) }
        let administratorSource = try browserAdministrator.map { try stage($0.child) }
        let bootstrapSource = try browserBootstrapFD.map { try stage($0) }
        // Stage low stdio sources before the first action can overwrite them.
        let stdinSource = try stdinFD.map { $0 < 8 ? try stage($0) : $0 }
        let stdoutSource = try stdoutPipeWriteFD.map { $0 < 8 ? try stage($0) : $0 }
        var actions: posix_spawn_file_actions_t? = nil
        var attributes: posix_spawnattr_t? = nil
        guard posix_spawn_file_actions_init(&actions) == 0 else { throw HostFailure("helper spawn setup failed") }
        defer { posix_spawn_file_actions_destroy(&actions) }
        guard posix_spawnattr_init(&attributes) == 0 else { throw HostFailure("helper spawn setup failed") }
        defer { posix_spawnattr_destroy(&attributes) }
        // Close every descriptor not named below; reset signal dispositions; own
        // process group so terminal job control never targets the helper.
        let flags = Int16(POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETPGROUP)
        guard posix_spawnattr_setflags(&attributes, flags) == 0 else { throw HostFailure("helper spawn flags failed") }
        var none = sigset_t(); sigemptyset(&none); posix_spawnattr_setsigmask(&attributes, &none)
        var all = sigset_t(); sigfillset(&all); posix_spawnattr_setsigdefault(&attributes, &all)
        posix_spawnattr_setpgroup(&attributes, 0)
        if let stdinSource {
            guard posix_spawn_file_actions_adddup2(&actions, stdinSource, 0) == 0 else { throw HostFailure("helper stdin setup failed") }
        } else {
            guard posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0) == 0 else { throw HostFailure("helper stdin setup failed") }
        }
        if let stdoutSource {
            guard posix_spawn_file_actions_adddup2(&actions, stdoutSource, 1) == 0,
                  posix_spawn_file_actions_addopen(&actions, 2, log.path, O_WRONLY | O_APPEND | O_CREAT, 0o600) == 0
            else { throw HostFailure("helper output setup failed") }
        } else {
            guard posix_spawn_file_actions_addopen(&actions, 1, log.path, O_WRONLY | O_APPEND | O_CREAT, 0o600) == 0,
                  posix_spawn_file_actions_adddup2(&actions, 1, 2) == 0
            else { throw HostFailure("helper output setup failed") }
        }
        if let lockSource {
            guard posix_spawn_file_actions_adddup2(&actions, lockSource, 3) == 0 else { throw HostFailure("helper lock setup failed") }
        }
        if let controlSource {
            guard posix_spawn_file_actions_adddup2(&actions, controlSource, 4) == 0 else { throw HostFailure("app control setup failed") }
        }
        if let browserSource {
            guard posix_spawn_file_actions_adddup2(&actions, browserSource, 5) == 0 else { throw HostFailure("browser control setup failed") }
        }
        if let surfaceSource {
            guard posix_spawn_file_actions_adddup2(&actions, surfaceSource, 6) == 0 else { throw HostFailure("browser surface setup failed") }
        }
        if let administratorSource {
            guard posix_spawn_file_actions_adddup2(&actions, administratorSource, 7) == 0 else { throw HostFailure("browser administrator setup failed") }
        }
        if let bootstrapSource, posix_spawn_file_actions_adddup2(&actions, bootstrapSource, 8) != 0 {
            throw HostFailure("browser bootstrap setup failed")
        }
        let controlEndpoint = try control.map { RuntimeMCPControl(descriptor: try $0.retainParent()) }
        // A close request names the parent's fd. If a remap has already
        // replaced it, the new child destination must stay open (e.g. when a
        // work-hub pipe's read end occupied a stdio slot).
        var childDestinations: Set<Int32> = [0, 1, 2]
        if lockSource != nil { childDestinations.insert(3) }
        if control != nil || relayControl != nil { childDestinations.insert(4) }
        if browserControl != nil { childDestinations.insert(5) }
        if browserSurface != nil { childDestinations.insert(6) }
        if browserAdministrator != nil { childDestinations.insert(7) }
        if bootstrapSource != nil { childDestinations.insert(8) }
        for fd in closeFDs where !childDestinations.contains(fd) {
            guard posix_spawn_file_actions_addclose(&actions, fd) == 0 else { throw HostFailure("helper descriptor close setup failed") }
        }
        guard posix_spawn_file_actions_addchdir_np(&actions, root.path) == 0 else { throw HostFailure("helper working directory setup failed") }
        // Clean environment: no inherited ambient secrets, proxies or loader knobs.
        let environment = ["PATH=/usr/bin:/bin:/usr/sbin:/sbin", "HOME=" + NSHomeDirectory(),
                           "TMPDIR=" + root.appendingPathComponent("tmp").path + "/", "LANG=C"]
        let argv = [executable.path] + arguments
        var cArgs = argv.map { strdup($0) } + [nil]
        var cEnv = environment.map { strdup($0) } + [nil]
        defer { cArgs.forEach { free($0) }; cEnv.forEach { free($0) } }
        var pid: pid_t = 0
        let status = posix_spawn(&pid, executable.path, &actions, &attributes, &cArgs, &cEnv)
        guard status == 0 else { throw HostFailure("runtime helper spawn failed (\(status))") }
        let helper = RuntimeHelperProcess(pid: pid, terminationSignal: terminationSignal)
        helper.mcpControl = controlEndpoint
        if let browserControl {
            helper.browserControl = RuntimeBrowserControl(descriptor: try browserControl.retainParent(),
                reap: { [weak helper] in helper?.terminate(grace: 0) })
        }
        if let browserAdministrator {
            helper.browserAdministrator = RuntimeBrowserAdministrator(descriptor: try browserAdministrator.retainParent(),
                reap: { [weak helper] in helper?.terminate(grace: 0) })
        }
        controlEndpoint?.setFailureHandler { [weak helper] in helper?.terminate(grace: 0) }
        let source = DispatchSource.makeProcessSource(identifier: pid, eventMask: .exit, queue: .global(qos: .userInitiated))
        source.setEventHandler { onExit(pid) }
        helper.source = source
        source.resume()
        return helper
    }
    private let terminationSignal: Int32
    private init(pid: pid_t, terminationSignal: Int32 = SIGTERM) {
        self.pid = pid
        self.terminationSignal = terminationSignal
    }
    /// Non-blocking liveness; reaps a dead child exactly once.
    var isAlive: Bool {
        lock.lock(); defer { lock.unlock() }
        return isAliveLocked()
    }
    private func isAliveLocked() -> Bool {
        if reaped { return false }
        var status: Int32 = 0
        let result = waitpid(pid, &status, WNOHANG)
        if result == pid || (result < 0 && errno == ECHILD) { reaped = true; return false }
        return true
    }
    /// Signal -> bounded wait -> SIGKILL. Always reaps; never leaves an orphan.
    func terminate(grace: TimeInterval = 2) {
        lock.lock(); defer { lock.unlock() }
        source?.cancel(); source = nil
        mcpControl?.close()
        guard isAliveLocked() else { return }
        _ = kill(pid, terminationSignal)
        let deadline = Date().addingTimeInterval(grace)
        while Date() < deadline {
            if !isAliveLocked() { return }
            usleep(5_000)
        }
        _ = kill(pid, SIGKILL)
        if !reaped { var status: Int32 = 0; while waitpid(pid, &status, 0) < 0 && errno == EINTR {}; reaped = true }
    }
    deinit { terminate(grace: 0.5) }
}

/// Process custody independent of the executor actor: AppKit's reply deadline
/// must reap children even if that actor is blocked in startup or socket work.
/// The same lock serializes spawn with the irreversible termination latch, so
/// a late actor handoff cannot create a child after the final reap.
final class RuntimeHelperCustody: @unchecked Sendable {
    private let lock = NSLock()
    private var children: [RuntimeHelperProcess] = []
    private var terminating = false
    private var stopping = false
    private var browserStartAllowed = false
    func beginBrowserStart() throws {
        try lock.withLock {
            guard !terminating, children.isEmpty else { throw HostFailure("Runtime already supervised") }
            browserStartAllowed = true
        }
    }
    func spawnBrowser(_ create: () throws -> RuntimeHelperProcess) throws -> RuntimeHelperProcess {
        try lock.withLock {
            guard !terminating, browserStartAllowed else { throw HostFailure("Browser startup fenced") }
            let child = try create()
            children.append(child); stopping = false
            return child
        }
    }
    /// Reap before SDK/native teardown, independently of a busy executor actor.
    func fenceBrowser() {
        lock.withLock {
            browserStartAllowed = false
            for child in children where child.browserControl != nil { child.terminate(grace: 0) }
        }
    }
    func spawn(_ create: () throws -> RuntimeHelperProcess) throws -> RuntimeHelperProcess {
        lock.lock(); defer { lock.unlock() }
        guard !terminating else { throw HostFailure("Runtime is terminating") }
        let helper = try create()
        children.append(helper); stopping = false
        return helper
    }
    func currentMCPControl() -> RuntimeMCPControl? {
        lock.withLock {
            guard !terminating, !stopping else { return nil }
            return children.compactMap(\.mcpControl).first
        }
    }
    func requestStop() {
        lock.lock(); defer { lock.unlock() }
        stopping = true
    }
    func isUnexpectedExit(_ pid: pid_t) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard !terminating, !stopping, children.contains(where: { $0.pid == pid }) else { return false }
        // NOTE_EXIT is authoritative; reap all supervised children cleanly.
        for child in children { child.terminate(grace: 0) }
        children = []
        return true
    }
    func clearStopped() {
        lock.lock(); defer { lock.unlock() }
        children = []
    }
    func beginTermination() {
        lock.lock(); defer { lock.unlock() }
        terminating = true
    }
    func finishTermination() {
        lock.lock(); defer { lock.unlock() }
        terminating = true
        for child in children { child.terminate(grace: 0) }
        children = []
    }
}

/// Byte-identical surface frames over the helper socket. send() keeps the
/// embedded transport contract: false means retry the same bytes later.
final class RuntimeHelperLink {
    private let transport: SurfaceSocketTransport
    init(socket path: String, profile: SurfaceContractProfile) throws {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw HostFailure("helper socket unavailable") }
        var address = sockaddr_un(); address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8)
        guard bytes.count < MemoryLayout.size(ofValue: address.sun_path) else { Darwin.close(fd); throw HostFailure("helper socket path too long") }
        withUnsafeMutableBytes(of: &address.sun_path) { raw in raw.copyBytes(from: bytes); raw[bytes.count] = 0 }
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        guard connected == 0 else { Darwin.close(fd); throw HostFailure("helper socket not ready") }
        do { transport = try SurfaceSocketTransport(authenticatedDescriptor: fd, runtimeUID: getuid(), contractProfile: profile) }
        catch { Darwin.close(fd); throw error }
    }
    func send(_ bytes: [UInt8]) throws -> Bool {
        guard try transport.flush() else { return false }
        try transport.enqueue(bytes)
        _ = try transport.flush()
        return true
    }
    func receive() throws -> [UInt8]? { _ = try transport.flush(); return try transport.receive() }
    func receive(within seconds: TimeInterval) throws -> [UInt8]? {
        let deadline = Date().addingTimeInterval(seconds)
        repeat {
            if let frame = try receive() { return frame }
            usleep(1_000)
        } while Date() < deadline
        return nil
    }
    func close() { transport.close() }
}

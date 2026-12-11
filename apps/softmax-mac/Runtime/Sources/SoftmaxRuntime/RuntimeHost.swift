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

public enum RuntimeState: String, Sendable { case running, stopped, error }
public struct InstalledCoglet: Identifiable, Sendable {
    public let id: String
    public let version: String
    public let status: RuntimeState
}
public struct RuntimeAction: Sendable, Equatable {
    public let capability: String
    public let arguments: CBORValue
    public let text: String?
    public let expression: String?
    public let stream: String?
    public let chunk: UInt64?
    public let final: Bool
    public let intensity: UInt64?
    public let durationMS: UInt64?
    public let owner: String
    public let id: String
    public let epoch: UInt64
    public let deadline: UInt64
    /// Captured from the SDK-staged (turn, epoch) binding, never provider input
    /// or the current UI session at delivery time. Nil is deliberately unroutable.
    public internal(set) var speechProviderGeneration: String?
    let ticket = UUID()
    init(action: CBORValue, epoch: UInt64) {
        capability = action["capability"]!.hostText!
        arguments = action["args"] ?? .map([])
        text = action["args"]?["text"]?.hostText
        expression = action["args"]?["expression"]?.hostText
        stream = action["args"]?["stream"]?.hostText
        if case .unsigned(let value) = action["args"]?["chunk"] { chunk = value } else { chunk = nil }
        final = action["args"]?["final"] == .boolean(true)
        if case .unsigned(let value) = action["args"]?["intensity"] { intensity = value } else { intensity = nil }
        if case .unsigned(let value) = action["args"]?["duration_ms"] { durationMS = value } else { durationMS = nil }
        owner = action["coglet"]!.hostText!; id = action["id"]!.hostText!; self.epoch = epoch
        if case .unsigned(let value) = action["deadline"] { deadline = value } else { deadline = 0 }
    }
    mutating func bindSpeechProvider(_ providers: [String: (epoch: UInt64, turn: CBORValue)]) {
        speechProviderGeneration = nil
        guard capability == "speech.work_result" else { return }
        let matches = providers.filter {
            arguments["epoch"] == .unsigned($0.value.epoch) && arguments["turn"] == $0.value.turn
        }
        // Ambiguous provenance must never disclose a result to either session.
        if matches.count == 1 { speechProviderGeneration = matches.first?.key }
    }
}
private extension CBORValue {
    var hostText: String? { if case .text(let value) = self { value } else { nil } }
}

// Shared by the runtime supervisor and its private native MCP control channel.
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
                      terminationSignal: Int32 = SIGTERM,
                      onExit: @escaping @Sendable (pid_t) -> Void) throws -> RuntimeHelperProcess {
        var stagedFDs: [Int32] = []
        defer { stagedFDs.forEach { _ = Darwin.close($0) } }
        func stage(_ fd: Int32) throws -> Int32 {
            let copy = fcntl(fd, F_DUPFD_CLOEXEC, 8)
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
private final class RuntimeHelperCustody: @unchecked Sendable {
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

/// Every helper handle and SDK object is confined to this background actor.
/// No helper I/O happens on MainActor or a real-time audio callback.
private actor RuntimeExecutor {
    let root: URL
    private var link: RuntimeHelperLink?
    private var helper: RuntimeHelperProcess?
    private var workHub: RuntimeHelperProcess?
    private var installedBrowser: RuntimeInstalledBrowserProcess?
    private let onHelperExit: @Sendable (pid_t) -> Void
    private let custody: RuntimeHelperCustody
    private var stopping = false
    private var session: SurfaceSession?
    private let sink: PendingFaceSink
    private var backend: RuntimeSurfaceBackend?
    private var appConnection: AppSurfaceConnection?
    private var browserConnection: BrowserSurfaceConnection?
    private var screenConnection: ExtensionSurfaceConnection?
    private var macOSConnection: ExtensionSurfaceConnection?
    private var macOSResourceGranted = false
    private var overlayConnection: ExtensionSurfaceConnection?
    private var overlayResourceGranted = false
    private var owner: String?
    private var token: NativeObservationToken?
    private var providerWork: [String: (epoch: UInt64, turn: CBORValue)] = [:]
    private var queued: [[UInt8]] = []
    private var lockFD: Int32 = -1
    private var active = false
    private var generation: UInt64?
    #if COGLET_RUNTIME_TEST_HOOKS
    struct TimingConfiguration: Sendable {
        var helperReadyPollMicroseconds: useconds_t = 10_000
        var settledMaxWait: TimeInterval = 5
        var settledPollMicroseconds: useconds_t = 2_000
        var healthPollInterval: Duration = .milliseconds(100)
    }
    var peerClockSampler: (@Sendable () throws -> RuntimePeerClockSample)?
    func setPeerClockSampler(_ sampler: (@Sendable () throws -> RuntimePeerClockSample)?) { peerClockSampler = sampler }
    private var timing = TimingConfiguration()
    private var pumpDiagnostics: [String] = []
    private func tracePump(_ value: String) {
        if pumpDiagnostics.count == 4096 { pumpDiagnostics.removeFirst() }
        pumpDiagnostics.append("t=\(now()) " + value)
    }
    private func traceFrame(_ prefix: String, _ bytes: [UInt8]) {
        guard let value = try? CBORCodec.decodeProfile(bytes) else { tracePump(prefix + " invalid"); return }
        let body = value["body"]
        let id = body?["action"]?["id"]?.hostText ?? body?["id"]?.hostText ?? "-"
        let accepted = body?["accepted"].map { String(describing: $0) } ?? "-"
        tracePump(prefix + " " + (value["type"]?.hostText ?? "?") + " id=" + id + " accepted=" + accepted)
    }
    func setTimingForTesting(_ timing: TimingConfiguration) { self.timing = timing }
    func diagnosticsForTesting() -> [String] { pumpDiagnostics }
    func blockForTesting(entered: DispatchSemaphore, release: DispatchSemaphore) {
        entered.signal()
        release.wait()
    }
    #endif
    init(root: URL, output: RuntimeFaceOutput, custody: RuntimeHelperCustody,
         onHelperExit: @escaping @Sendable (pid_t) -> Void) {
        self.root = root; sink = PendingFaceSink(output: output); self.custody = custody; self.onHelperExit = onHelperExit
    }
    var helperPID: pid_t? { helper?.pid }
    private func now() -> UInt64 { DispatchTime.now().uptimeNanoseconds / 1_000 }
    private func log(_ message: String) {
        // Diagnostics never contain transcript/config/guest bytes.
        let url = root.appendingPathComponent("logs/runtime.log")
        let raw = Data(("\(Date().ISO8601Format()) \(message)\n").utf8)
        if !FileManager.default.fileExists(atPath: url.path) {
            FileManager.default.createFile(atPath: url.path, contents: nil, attributes: [.posixPermissions: 0o600])
        }
        if let file = try? FileHandle(forWritingTo: url) { defer { try? file.close() }; try? file.seekToEnd(); try? file.write(contentsOf: raw) }
    }
    private func requireHelper(_ operation: String) throws {
        #if COGLET_RUNTIME_TEST_HOOKS
        tracePump("helper check \(operation) alive=\(helper?.isAlive ?? false)")
        #endif
        guard let helper, helper.isAlive else { throw HostFailure("\(operation) failed: runtime helper exited; see runtime log") }
    }
    /// A Softmax.app that died without Quit (crash, SIGKILL) leaves its helper
    /// orphaned and still holding host.lock as fd 3. Reclaim it only when the
    /// recorded pid is a `cogletd` owned by this user AND reparented to launchd,
    /// so a second live app instance never kills a supervised helper.
    private func reclaimOrphanedHelper() -> Bool {
        let pidURL = root.appendingPathComponent("helper/cogletd.pid")
        guard let text = try? String(contentsOf: pidURL, encoding: .utf8),
              let pid = pid_t(text.trimmingCharacters(in: .whitespacesAndNewlines)), pid > 1, helper?.pid != pid else { return false }
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, pid]
        guard sysctl(&mib, 4, &info, &size, nil, 0) == 0, size > 0,
              info.kp_eproc.e_ppid == 1, info.kp_eproc.e_ucred.cr_uid == getuid() else { return false }
        var path = [CChar](repeating: 0, count: 4096)
        guard proc_pidpath(pid, &path, UInt32(path.count)) > 0,
              URL(fileURLWithPath: String(cString: path)).lastPathComponent == "cogletd" else { return false }
        log("reclaiming orphaned runtime helper")
        _ = kill(pid, SIGTERM)
        var deadline = Date().addingTimeInterval(2)
        while kill(pid, 0) == 0, Date() < deadline { usleep(5_000) }
        if kill(pid, 0) == 0 {
            _ = kill(pid, SIGKILL)
            deadline = Date().addingTimeInterval(2)
            while kill(pid, 0) == 0, Date() < deadline { usleep(5_000) }
        }
        try? FileManager.default.removeItem(at: pidURL)
        return kill(pid, 0) != 0
    }
    private func writePrivate(_ data: Data, _ url: URL) throws {
        try? FileManager.default.removeItem(at: url)
        guard FileManager.default.createFile(atPath: url.path, contents: data, attributes: [.posixPermissions: 0o600]) else {
            throw HostFailure("Cannot write private runtime helper input")
        }
    }
    func prepareInstalledBrowser(configURL: URL, browserDirectory: URL,
                                 bootstrap: RuntimeBrowserBootstrap, generation: UInt64) throws -> BrowserSurfaceMailbox {
        guard !active else { throw HostFailure("Runtime already running") }
        let fm = FileManager.default
        for directory in [root, root.appendingPathComponent("logs"), root.appendingPathComponent("tmp")] {
            try fm.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        }
        lockFD = Darwin.open(root.appendingPathComponent("host.lock").path, O_CREAT | O_RDWR | O_CLOEXEC, 0o600)
        guard lockFD >= 0, flock(lockFD, LOCK_EX | LOCK_NB) == 0 else {
            cleanup(); throw HostFailure("Runtime directory already supervised")
        }
        do {
            func binding(_ directory: URL) throws -> (String, String) {
                let data = try Data(contentsOf: directory.appendingPathComponent("binding.json"))
                guard let value = try JSONSerialization.jsonObject(with: data) as? [String: Any],
                      let surface = value["surface"] as? String,
                      let owners = value["permitted_coglets"] as? [String], owners.count == 1 else {
                    throw HostFailure("Invalid installed runtime binding")
                }
                return (surface, owners[0])
            }
            let (speechSource, origin) = try binding(root)
            let (browserSource, executor) = try binding(browserDirectory)
            let selection = try RuntimeInstalledBrowserSelection(configURL: configURL,
                speechConfiguration: Data(contentsOf: root.appendingPathComponent("runtime.json")),
                speechIdentity: speechSource, owner: origin,
                browserConfiguration: Data(contentsOf: browserDirectory.appendingPathComponent("runtime.json")),
                browserIdentity: browserSource, browserOwner: executor)
            let executable = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/coglet-browser-host")
            guard fm.isExecutableFile(atPath: executable.path) else { throw HostFailure("Bundled installed browser host missing") }
            let process = try RuntimeInstalledBrowserProcess(selection: selection, bootstrap: bootstrap) { input, output, control, surface, admin in
                try custody.spawnBrowser {
                    try RuntimeHelperProcess.spawn(executable: executable, arguments: ["--config", configURL.path],
                        root: root, log: root.appendingPathComponent("logs/browser-host.log"), lockFD: lockFD,
                        stdoutPipeWriteFD: output.child, stdinFD: input.child,
                        browserControl: control, browserSurface: surface, browserAdministrator: admin, onExit: onHelperExit)
                }
            }
            installedBrowser = process; helper = process.child; self.generation = generation; owner = origin
            active = true
            return process.mailbox
        } catch { cleanup(); throw error }
    }
    private func currentInstalledBrowser(_ expected: UInt64) throws -> RuntimeInstalledBrowserProcess {
        guard generation == expected, let installedBrowser else { throw HostFailure("Original installed browser unavailable") }
        return installedBrowser
    }
    func browserMedia(_ command: RuntimeBrowserMediaCommand, generation: UInt64) throws {
        let process = try currentInstalledBrowser(generation)
        do { try process.sendMedia(command) }
        catch { cleanup(); throw error }
    }
    func browserReceiveMedia(generation: UInt64) throws -> String? {
        let process = try currentInstalledBrowser(generation)
        do { return try process.receiveMedia() }
        catch { cleanup(); throw error }
    }
    func browserPendingDecisions(generation: UInt64) throws -> RuntimeBrowserPendingDecisions {
        let process = try currentInstalledBrowser(generation)
        do { return try process.pendingDecisions() }
        catch { cleanup(); throw error }
    }
    func browserDecide(_ decision: RuntimeBrowserDecision, request: String, allow: Bool, generation: UInt64) throws {
        let process = try currentInstalledBrowser(generation)
        do { try process.decide(decision, request: request, allow: allow) }
        catch { cleanup(); throw error }
    }
    func finishInstalledBrowser(browserDirectory: URL, generation expected: UInt64) throws -> [InstalledCoglet] {
        do {
            guard generation == expected, let installedBrowser else { throw HostFailure("Browser startup superseded") }
            // Existing independently provisioned histories only. Missing/killed
            // ledgers are NEVER reset or adopted by this acquisition path.
            try installedBrowser.finish(
                browserStore: FileSurfaceLedger(directory: browserDirectory.appendingPathComponent("surface"), newIdentity: false),
                speechStore: FileSurfaceLedger(directory: root.appendingPathComponent("surface"), newIdentity: false), backend: sink)
            session = installedBrowser.session; token = installedBrowser.token
            sink.output.resume()
            return try [root, browserDirectory].map { directory in
                let config = try JSONSerialization.jsonObject(with: Data(contentsOf: directory.appendingPathComponent("runtime.json"))) as? [String: Any]
                guard let manifest = (config?["setup"] as? [String: Any])?["manifest"] as? [String: Any],
                      let id = manifest["id"] as? String else { throw HostFailure("Installed manifest unavailable") }
                return InstalledCoglet(id: id, version: manifest["version"] as? String ?? "unknown", status: .running)
            }
        } catch { cleanup(); throw error }
    }
    /// Translate the unchanged installed runtime.json into the daemon's service
    /// arguments: identical WAL, setup, native schedule, profile and catalog pin.
    private func launchHelper(binding: URL, config: [String: Any], wal: String, profile: SurfaceContractProfile,
                              cogletID: String, faceWork: FaceWorkProvisioning?, workRouter: WorkRouterConfig?,
                              localReset: Bool) throws {
        let fm = FileManager.default
        for directory in ["helper", "tmp"] {
            try fm.createDirectory(at: root.appendingPathComponent(directory), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.appendingPathComponent(directory).path)
        }
        // The daemon creates the socket's 0700 parent and the 0600 socket itself.
        // Production (~/Library/Application Support/Softmax/runtime/run/s) fits
        // sun_path. Deep test roots fall back to a per-user, per-root private
        // directory; the daemon refuses any parent not owned by us with 0700.
        var socketDirectory = root.appendingPathComponent("run")
        if socketDirectory.path.utf8.count > 96 {
            var hash: UInt64 = 0xcbf29ce484222325
            for byte in root.standardizedFileURL.path.utf8 { hash = (hash ^ UInt64(byte)) &* 0x100000001b3 }
            let tmpRoot = FileManager.default.fileExists(atPath: "/private/tmp") ? "/private/tmp" : "/tmp"
            socketDirectory = URL(fileURLWithPath: "\(tmpRoot)/cogletd-\(getuid())-\(String(hash, radix: 16))")
        }
        let socket = socketDirectory.appendingPathComponent("s")
        let routerSocket = socketDirectory.appendingPathComponent("r")
        try? fm.removeItem(at: socket) // we hold host.lock: any socket here is stale
        try? fm.removeItem(at: routerSocket)
        guard var setup = config["setup"] as? [String: Any] else { throw HostFailure("Invalid installed runtime configuration") }
        if let schedule = config["native_schedule"] { setup["native_schedule"] = schedule }
        let setupURL = root.appendingPathComponent("helper/setup.json")
        try writePrivate(try JSONSerialization.data(withJSONObject: setup, options: [.sortedKeys]), setupURL)
        var arguments = ["--surface-service-socket", socket.path, binding.path, String(getuid()), wal, setupURL.path]
        // Only the explicit operator restart may retire expired retransmissions.
        // Normal launch keeps the historical retention refusal unchanged.
        if localReset { arguments += ["--reconcile-retained-dispatches"] }
        if let selected = setup["contract_profile"] as? String { arguments += ["--contract-profile", selected] }
        let catalogRecords: [[String: Any]]
        if let catalog = config["trusted_extension_catalog"] as? [String: Any] {
            catalogRecords = [catalog]
        } else if let catalogs = config["trusted_extension_catalogs"] as? [[String: Any]] {
            catalogRecords = catalogs
        } else {
            catalogRecords = []
        }
        for (index, catalog) in catalogRecords.enumerated() {
            guard let json = catalog["json"] as? String, let pin = catalog["sha256"] as? String, catalog.count == 2 else {
                throw HostFailure("Invalid trusted extension catalog configuration")
            }
            let catalogURL = root.appendingPathComponent("helper/catalog-\(index).json")
            try writePrivate(Data(json.utf8), catalogURL)
            arguments += ["--trusted-extension-catalog", catalogURL.path, pin]
        }
        if let workRouter {
            arguments += ["--additional-surface-binding", routerSocket.path, workRouter.routerBindingURL.path, String(getuid())]
        }
        stopping = false
        let child = try custody.spawn {
            try RuntimeHelperProcess.spawn(executable: try RuntimeHelperProcess.executable(), arguments: arguments,
                root: root, log: root.appendingPathComponent("logs/cogletd.log"), lockFD: lockFD,
                control: RuntimeControlPair(), onExit: onHelperExit)
        }
        helper = child
        try? writePrivate(Data("\(child.pid)\n".utf8), root.appendingPathComponent("helper/cogletd.pid"))
        #if COGLET_RUNTIME_TEST_HOOKS
        tracePump("helper spawned pid=\(child.pid)")
        #endif
        let deadline = Date().addingTimeInterval(30)
        #if COGLET_RUNTIME_TEST_HOOKS
        let pollInterval = timing.helperReadyPollMicroseconds
        #else
        let pollInterval: useconds_t = 10_000
        #endif
        while true {
            guard child.isAlive else { throw HostFailure("Runtime helper exited during startup; see runtime log") }
            if let connected = try? RuntimeHelperLink(socket: socket.path, profile: profile) {
                link = connected
                break
            }
            guard Date() < deadline else { throw HostFailure("Runtime helper did not become ready") }
            usleep(pollInterval)
        }
        if let faceWork, let workRouter {
            try launchWorkHub(config: workRouter, work: faceWork, cogletID: cogletID, routerSocket: routerSocket)
        }
    }

    private var workClockRelay: RuntimeWorkClockRelay?

    private func launchWorkHub(config: WorkRouterConfig, work: FaceWorkProvisioning, cogletID: String, routerSocket: URL) throws {
        let serveConfigURL = root.appendingPathComponent("helper/work_hub_config.json")
        guard let control = helper?.mcpControl else { throw HostFailure("Runtime clock control unavailable") }
        let channel = try RuntimeControlPair()
        let relay = RuntimeWorkClockRelay(descriptor: try channel.retainParent(), control: control)
        relay.start()
        workClockRelay = relay
        let mapping = try control.sampleWorkClock()
        #if COGLET_RUNTIME_TEST_HOOKS
        // Recollect for EVERY helper incarnation, including explicit restart.
        // Never persist this measured offset or reuse an entered fixture's epoch.
        let config = try peerClockSampler.map { try config.applyingPeerClock($0(), origin: mapping) } ?? config
        #endif
        let serveData = try config.buildServeConfigJSON(work: work, cogletID: cogletID, routerSocket: routerSocket,
                                                      runtimeClock: mapping, workClockRelay: true)
        try writePrivate(serveData, serveConfigURL)
        var fds: [Int32] = [0, 0]
        guard pipe(&fds) == 0 else { throw HostFailure("Cannot open work router readiness pipe") }
        let readFD = fds[0], writeFD = fds[1]
        _ = fcntl(readFD, F_SETFD, FD_CLOEXEC)
        let hubChild: RuntimeHelperProcess
        do {
            hubChild = try custody.spawn {
                try RuntimeHelperProcess.spawn(
                    executable: config.hubExecutable,
                    arguments: ["serve", config.hubStateDir.path, serveConfigURL.path],
                    root: root,
                    log: root.appendingPathComponent("logs/work-hub.log"),
                    lockFD: nil,
                    stdoutPipeWriteFD: writeFD,
                    closeFDs: [readFD],
                    relayControl: channel,
                    terminationSignal: SIGINT,
                    onExit: onHelperExit
                )
            }
        } catch {
            Darwin.close(readFD)
            Darwin.close(writeFD)
            throw error
        }
        Darwin.close(writeFD)
        defer { Darwin.close(readFD) }
        workHub = hubChild
        var line = Data()
        var buf = [UInt8](repeating: 0, count: 1024)
        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            var pfd = pollfd(fd: readFD, events: Int16(POLLIN), revents: 0)
            let remainingMS = Int32(max(1, min(200, deadline.timeIntervalSinceNow * 1000)))
            let rc = poll(&pfd, 1, remainingMS)
            if rc > 0 {
                let n = read(readFD, &buf, buf.count)
                if n > 0 {
                    line.append(contentsOf: buf[..<n])
                    if line.count > 16_384 { throw HostFailure("Work router readiness line exceeded bound") }
                    if let nl = line.firstIndex(of: 10) {
                        let first = line[..<nl]
                        guard let obj = try? JSONSerialization.jsonObject(with: first) as? [String: Any],
                              obj["hub"] as? String != nil else {
                            throw HostFailure("Work router readiness invalid")
                        }
                        return
                    }
                } else if n == 0 {
                    break
                }
            } else if rc == 0 && !hubChild.isAlive {
                break
            }
        }
        throw HostFailure("Work router did not become ready")
    }
    func start(localReset: Bool, generation: UInt64, appMailbox: AppSurfaceMailbox? = nil,
               appCapture: AppSurfaceCapture? = nil, browserMailbox: BrowserSurfaceMailbox? = nil,
               requireFreshTaskStream: Bool = false,
               screenHandler: (any ExtensionSurfaceHandler)? = nil,
               screenMailbox: ExtensionSurfaceMailbox? = nil,
               screenSnapshots: [String: CBORValue] = [:],
               overlayHandler: (any ExtensionSurfaceHandler)? = nil,
               overlayMailbox: ExtensionSurfaceMailbox? = nil,
               overlaySnapshots: [String: CBORValue] = [:],
               macOSHandler: (any ExtensionSurfaceHandler)? = nil,
               macOSMailbox: ExtensionSurfaceMailbox? = nil,
               macOSSnapshots: [String: CBORValue] = [:]) throws -> [InstalledCoglet] {
        guard !active else { throw HostFailure("Runtime already running") }
        #if COGLET_RUNTIME_TEST_HOOKS
        tracePump("start begin generation=\(generation) localReset=\(localReset)")
        #endif
        let fm = FileManager.default
        try fm.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try fm.createDirectory(at: root.appendingPathComponent("logs"), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)
        try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.appendingPathComponent("logs").path)
        lockFD = Darwin.open(root.appendingPathComponent("host.lock").path, O_CREAT | O_RDWR | O_CLOEXEC, 0o600)
        if lockFD >= 0, flock(lockFD, LOCK_EX | LOCK_NB) != 0 { _ = reclaimOrphanedHelper() }
        guard lockFD >= 0, flock(lockFD, LOCK_EX | LOCK_NB) == 0 else { cleanup(); throw HostFailure("Runtime directory already supervised") }
        do {
            let binding = try Data(contentsOf: root.appendingPathComponent("binding.json"))
            let configuration = try Data(contentsOf: root.appendingPathComponent("runtime.json"))
            guard let config = try JSONSerialization.jsonObject(with: configuration) as? [String: Any],
                  let setup = config["setup"] as? [String: Any], let manifest = setup["manifest"] as? [String: Any],
                  let id = manifest["id"] as? String,
                  let wal = config["wal"] as? String,
                  URL(fileURLWithPath: wal).standardizedFileURL.deletingLastPathComponent() == root.standardizedFileURL,
                  let bindingValue = try JSONSerialization.jsonObject(with: binding) as? [String: Any],
                  let identity = bindingValue["surface"] as? String,
                  bindingValue["permitted_coglets"] as? [String] == [id] else {
                throw HostFailure("Invalid installed runtime configuration (one pinned coglet per coordinator)")
            }
            // A scheduler attempt may not inherit WAL/outbox/ledger work from a
            // preceding task. The minimal native endpoint requires a fresh
            // provisioned install per attempt; never delete/reset user history.
            let scheduledMarker = root.appendingPathComponent("browser-task-stream")
            if requireFreshTaskStream {
                guard !fm.fileExists(atPath: wal), !fm.fileExists(atPath: scheduledMarker.path),
                      (try Data(contentsOf: root.appendingPathComponent("surface/ledger.cbor"))) == Data([0xa0]) else {
                    throw HostFailure("Scheduled browser task requires a fresh provisioned runtime stream")
                }
                try Data("native-scheduled-stream-v1".utf8).write(to: scheduledMarker, options: .atomic)
                try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: scheduledMarker.path)
            } else {
                guard !fm.fileExists(atPath: scheduledMarker.path) else {
                    throw HostFailure("Scheduled browser stream cannot be reopened as an unbound local runtime")
                }
            }
            let provision = try RuntimeSurfaceProvision(configuration: configuration)
            try provision.validateBinding(surface: identity, coglet: id)
            // Provisioning is not authenticated registration, independent grants,
            // private-return authority or native bridge deployment. Until that
            // separately installed seam exists, never launch a browser-work guest
            // or silently route a v2 Face session through the historical service.
            guard provision.browserWork == nil else {
                throw HostFailure("Browser work unavailable: separately authenticated registration and authorized native bridge required")
            }
            var workRouter: WorkRouterConfig? = nil
            if let work = provision.faceWork {
                guard work.speechSource == identity else { throw HostFailure("Face work speech source does not match the authenticated binding") }
                guard let installedRouter = try WorkRouterConfig.loadIfInstalled(root: root, work: work, cogletID: id, speechIdentity: identity) else {
                    throw HostFailure("Face work unavailable: this app supervisor must install a separately authenticated router service and authorized executor")
                }
                workRouter = installedRouter
            }
            guard !provision.enablesApp || (appMailbox != nil && appCapture != nil) else {
                throw HostFailure("App surface native owner not installed")
            }
            guard !provision.enablesScreen || (screenHandler != nil && screenMailbox != nil) else {
                throw HostFailure("Screen surface native owner not installed")
            }
            guard !provision.enablesOverlay || (overlayHandler != nil && overlayMailbox != nil) else {
                throw HostFailure("Overlay surface native owner not installed")
            }
            guard !provision.enablesMacOS || (macOSHandler != nil && macOSMailbox != nil) else {
                throw HostFailure("macOS automation native owner not installed")
            }
            guard !provision.enablesBrowser || browserMailbox != nil else {
                throw HostFailure("Browser surface native owner not installed")
            }
            let operationNames = provision.operationNames, operations = provision.operations
            let screenBackend = (provision.enablesScreen && screenHandler != nil && screenMailbox != nil)
                ? ExtensionSurfaceBackend(mailbox: screenMailbox!, handler: screenHandler!) : nil
            let overlayBackend = (provision.enablesOverlay && overlayHandler != nil && overlayMailbox != nil)
                ? ExtensionSurfaceBackend(mailbox: overlayMailbox!, handler: overlayHandler!) : nil
            let macOSBackend = (provision.enablesMacOS && macOSHandler != nil && macOSMailbox != nil)
                ? ExtensionSurfaceBackend(mailbox: macOSMailbox!, handler: macOSHandler!) : nil
            let composite = RuntimeSurfaceBackend(face: sink, mailbox: provision.enablesApp ? appMailbox : nil,
                                                  browser: provision.enablesBrowser ? browserMailbox : nil,
                                                  screen: screenBackend, overlay: overlayBackend, macOS: macOSBackend)
            backend = composite
            try launchHelper(binding: root.appendingPathComponent("binding.json"), config: config, wal: wal,
                             profile: provision.profile, cogletID: id, faceWork: provision.faceWork, workRouter: workRouter,
                             localReset: localReset)
            active = true
            let ledgerDir = root.appendingPathComponent("surface")
            // Provisioning is an explicit installer operation, never inferred from
            // missing history at launch (including loss of the whole directory).
            let store = try FileSurfaceLedger(directory: ledgerDir, newIdentity: false)
            let resources = provision.resources
            let clock: () -> UInt64 = { DispatchTime.now().uptimeNanoseconds / 1_000 }
            // Keep intent.* grants off the speech SurfaceSession: work_service
            // independently grants Face intent.* only over the router socket.
            let speechOperations = operationNames.filter { !["intent.request", "intent.cancel", "intent.report"].contains($0) }
            let speechDefs = operations.filter { speechOperations.contains($0.name) }
            let grant = EffectiveSurfaceGrant(coglet: id, operations: speechOperations, resources: resources, expires: now() + 86_400_000_000)
            func makeSession() throws -> SurfaceSession {
                try SurfaceSession(identity: identity, boundCoglets: [id], operations: speechDefs, store: store,
                    backend: composite, contractProfile: provision.profile, trustedCatalog: provision.catalog,
                    initialGrants: [grant], clock: clock)
            }
            var surface = try makeSession()
            if surface.isKilled {
                guard localReset else { try surface.close(); throw HostFailure("Unclean surface restart: use Restart runtime for explicit local reconciliation") }
                surface.disconnect()
                try surface.localOperatorResetForNextConnection()
                surface = try makeSession()
            }
            owner = id; session = surface
            #if COGLET_RUNTIME_TEST_HOOKS
            tracePump("open begin")
            #endif
            #if COGLET_RUNTIME_TEST_HOOKS
            tracePump("open complete; hello/selection begin")
            #endif
            // Bootstrap sends ONLY hello, then consumes its selection. Caps and
            // grants stay in the SDK until all native/token custody is installed.
            try surface.start()
            guard let link, let hello = surface.drain().first, try link.send(hello), let selection = try link.receive(within: 10) else {
                throw HostFailure("Helper surface negotiation unavailable")
            }
            try surface.receive(selection)
            #if COGLET_RUNTIME_TEST_HOOKS
            tracePump("selection complete")
            #endif
            token = try surface.openNativeObservationSession(owner: id, epoch: surface.grantEpoch)
            if provision.enablesApp, let appMailbox, let appCapture {
                appConnection = try AppSurfaceConnection(session: surface, mailbox: appMailbox, grant: grant,
                    operations: speechDefs, capture: appCapture)
            }
            if provision.enablesBrowser, let browserMailbox {
                browserConnection = try BrowserSurfaceConnection(session: surface, mailbox: browserMailbox, grant: grant,
                    operations: operations)
            }
            if provision.enablesScreen, let screenMailbox {
                screenConnection = try ExtensionSurfaceConnection(session: surface, mailbox: screenMailbox, grant: grant,
                    operations: speechDefs, prefix: "screen.", snapshots: screenSnapshots)
            }
            if provision.enablesOverlay, let overlayMailbox {
                overlayConnection = try ExtensionSurfaceConnection(session: surface, mailbox: overlayMailbox, grant: grant,
                    operations: speechDefs, prefix: "overlay.", snapshots: overlaySnapshots)
                overlayResourceGranted = resources.contains("overlay.surface")
            } else {
                overlayResourceGranted = false
            }
            if provision.enablesMacOS, let macOSMailbox {
                macOSConnection = try ExtensionSurfaceConnection(session: surface, mailbox: macOSMailbox, grant: grant,
                    operations: speechDefs, prefix: "macos.", snapshots: macOSSnapshots)
                macOSResourceGranted = resources.contains("macos.gui")
            }
            try macOSConnection?.adoptSetupCustody(from: surface)
            try appConnection?.adoptSetupCustody(from: surface)
            try screenConnection?.adoptSetupCustody(from: surface)
            try overlayConnection?.adoptSetupCustody(from: surface)
            sink.output.resume()
            self.generation = generation
            // Any native extension or app guest must not see caps/grants or state
            // before MainActor attaches native listeners and publishes baseline.
            if appConnection == nil && screenConnection == nil && overlayConnection == nil && macOSConnection == nil {
                #if COGLET_RUNTIME_TEST_HOOKS
                tracePump("startup pump begin")
                #endif
                try pump()
                #if COGLET_RUNTIME_TEST_HOOKS
                tracePump("startup pump complete")
                #endif
            }
            log("runtime started")
            return [.init(id: id, version: manifest["version"] as? String ?? "unknown", status: .running)]
        } catch {
            #if COGLET_RUNTIME_TEST_HOOKS
            tracePump("start failure generation=\(generation) error=\(error)")
            #endif
            cleanup(); log("runtime startup failed"); throw error
        }
    }
    func pump() throws {
        if let installedBrowser {
            if let session { try sink.reconcile(session) }
            try installedBrowser.pump()
            return
        }
        guard let surface = session, let link else { return }
        try appConnection?.validate(surface); try browserConnection?.validate(surface)
        try screenConnection?.validate(surface)
        try overlayConnection?.validate(surface)
        try macOSConnection?.validate(surface)
        try backend?.reconcile(surface)
        try appConnection?.publishEvents(surface); try browserConnection?.publishEvents(surface)
        try screenConnection?.publishEvents(surface)
        try overlayConnection?.publishEvents(surface)
        try macOSConnection?.publishEvents(surface)
        for iteration in 0..<128 {
            try appConnection?.validate(surface); try browserConnection?.validate(surface)
            try screenConnection?.validate(surface)
            try overlayConnection?.validate(surface)
            try macOSConnection?.validate(surface)
            let generated = surface.drain()
            guard queued.count + generated.count <= 128 else { throw HostFailure("Surface control queue exhausted") }
            queued += generated
            while let first = queued.first {
                // A full runtime outbound queue causes send=would-block. Keep
                // identical bytes, but drain inbound frames before retrying.
                let sent: Bool
                if let appConnection { sent = try appConnection.emit(session: surface) { try link.send(first) } }
                else if let browserConnection { sent = try browserConnection.emit(session: surface) { try link.send(first) } }
                else { sent = try link.send(first) }
                guard sent else { break }
                #if COGLET_RUNTIME_TEST_HOOKS
                traceFrame("sent", first)
                #endif
                queued.removeFirst()
            }
            try appConnection?.validate(surface); try browserConnection?.validate(surface)
            try screenConnection?.validate(surface)
            try overlayConnection?.validate(surface)
            try macOSConnection?.validate(surface)
            if let raw = try link.receive() {
                #if COGLET_RUNTIME_TEST_HOOKS
                traceFrame("received", raw)
                #endif
                try appConnection?.validate(surface); try browserConnection?.validate(surface)
                try screenConnection?.validate(surface)
                try overlayConnection?.validate(surface)
                try macOSConnection?.validate(surface)
                try surface.receive(raw)
                try appConnection?.validate(surface); try browserConnection?.validate(surface)
                try screenConnection?.validate(surface)
                try overlayConnection?.validate(surface)
                try macOSConnection?.validate(surface)
            }
            else {
                #if COGLET_RUNTIME_TEST_HOOKS
                tracePump("pump nil iteration=\(iteration) queued=\(queued.count) actions=\(sink.actions.map(\.id))")
                #endif
                break
            }
            #if COGLET_RUNTIME_TEST_HOOKS
            if iteration == 127 { tracePump("pump capped queued=\(queued.count) actions=\(sink.actions.map(\.id))") }
            #endif
        }
        try requireHelper("runtime/guest")
    }
    private func pumpWithMaintenance(_ surface: SurfaceSession) throws {
        // Read pending peer frames before checking liveness, then send any
        // health or expiry frames through the normal connection custody checks.
        try pump()
        try surface.tick()
        try pump()
    }
    /// Over the helper socket guest output is asynchronous. After delivering an
    /// observation, pump until output arrives and the link goes quiet (bounded).
    private func pumpSettled(_ surface: SurfaceSession, maxWait: TimeInterval? = nil) throws {
        #if COGLET_RUNTIME_TEST_HOOKS
        let effectiveMaxWait = maxWait ?? timing.settledMaxWait
        let pollInterval = timing.settledPollMicroseconds
        #else
        let effectiveMaxWait = maxWait ?? 5
        let pollInterval: useconds_t = 2_000
        #endif
        let before = sink.actions.count
        let started = ContinuousClock.now
        let deadline = started + .seconds(effectiveMaxWait)
        // This synchronous wait owns the actor, so the periodic poll cannot
        // service the shared session while the guest has no output.
        let maintenanceInterval: Duration = .milliseconds(100)
        var nextMaintenance = started + maintenanceInterval
        try pumpWithMaintenance(surface)
        while sink.actions.count == before, ContinuousClock.now < deadline {
            usleep(pollInterval)
            let now = ContinuousClock.now
            if now >= nextMaintenance {
                try pumpWithMaintenance(surface)
                nextMaintenance = now + maintenanceInterval
            } else {
                try pump()
            }
        }
        try pump()
    }
    /// Drain only after SDK admission. Preserve the provider incarnation bound to
    /// the exact work tuple; a later connection may reuse the same native call ID.
    private func drainFaceActions() -> [RuntimeAction] {
        let actions = sink.actions.map { original in
            var action = original
            action.bindSpeechProvider(providerWork)
            return action
        }
        sink.actions = []
        return actions
    }
    func tick(generation expected: UInt64) throws -> [RuntimeAction] {
        guard generation == expected, let surface = session else { return [] }
        do {
            // No in-session renewal: local grants are finite. A healthy start or
            // explicit Restart issues the configured lease; neither expands policy.
            try pumpWithMaintenance(surface)
            return drainFaceActions()
        } catch { cleanup(); log("runtime fault; restart required"); throw error }
    }
    func appSource(generation expected: UInt64) -> (incarnation: UInt64, epoch: UInt64)? {
        guard generation == expected, let appConnection else { return nil }
        return (appConnection.incarnation, appConnection.epoch)
    }
    func extensionSources(generation expected: UInt64) -> (screen: Bool, overlay: Bool, overlayResource: Bool, macOS: Bool, macOSResource: Bool) {
        guard generation == expected else { return (false, false, false, false, false) }
        return (screenConnection != nil, overlayConnection != nil, overlayResourceGranted, macOSConnection != nil, macOSResourceGranted)
    }
    func finishAppStartup(generation expected: UInt64) throws {
        guard generation == expected else { throw HostFailure("Stale app startup") }
        do { try pump() }
        catch { cleanup(); throw error }
    }
    func transcript(_ text: String, generation expected: UInt64, outputEpoch: UInt64,
                    browserLifetime: BrowserTaskLifetime? = nil) throws -> [RuntimeAction] {
        guard generation == expected else { return [] }
        guard let session, let token else { throw HostFailure("Runtime not connected") }
        do {
            // Drain old guest output while reflex cancellation is still fenced.
            try pump()
            let resumed = sink.output.resume(ifCurrent: outputEpoch)
            #if COGLET_RUNTIME_TEST_HOOKS
            tracePump("transcript resume=\(resumed) requested=\(outputEpoch) actual=\(sink.output.epoch)")
            #endif
            guard resumed else { return [] }
            let utterance = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
            func publish() throws -> Bool {
                guard try session.publishObservation(token, kind: "speech.start", payload: .record([("utterance", .text(utterance)), ("position_ms", .unsigned(0))])) else { throw HostFailure("Speech grant expired or revoked") }
                guard try session.publishObservation(token, kind: "speech.end", payload: .record([("utterance", .text(utterance)), ("revision", .unsigned(1)), ("text", .text(text)), ("position_ms", .unsigned(0))])) else { throw HostFailure("Speech grant expired or revoked") }
                return true
            }
            guard browserLifetime?.isInputCurrent != false else { return [] }
            _ = try publish()
            // An admitted input may race terminal after it queued frames, but
            // this scheduled stream can NEVER acquire a successor lifetime.
            // Its mailbox immediately refuses all later browser effects.
            guard browserLifetime?.isInputCurrent != false else { return [] }
            try pumpSettled(session)
            return drainFaceActions()
        } catch { cleanup(); log("runtime speech delivery fault"); throw error }
    }
    func speechObservation(kind: String, payload: CBORValue, providerGeneration: String, generation expected: UInt64, outputEpoch: UInt64) throws -> (Bool, [RuntimeAction]) {
        guard generation == expected, let session, let token else { return (false, []) }
        try pump()
        guard sink.output.resume(ifCurrent: outputEpoch) else { return (false, []) }
        if kind == "speech.tool_call" {
            guard let captured = providerWork[providerGeneration] else { return (false, []) }
            if let installedBrowser {
                guard case .text(let turn) = captured.turn else { throw HostFailure("Original browser turn unavailable") }
                // Caller arguments are not admission authority. Only the SAME
                // original TLS owner supplies the retained original call.
                try installedBrowser.admitOriginalCall(turn: turn)
                return (true, drainFaceActions())
            }
            let request = CBORValue.record([("turn", captured.turn), ("call", payload["call"]!),
                ("epoch", .unsigned(captured.epoch)), ("name", .text("face." + (payload["name"]?.hostText ?? "invalid"))), ("arguments", payload["arguments"]!)])
            guard try session.stageSpeechWork(token, expectedEpoch: captured.epoch, requests: [request]) else { return (false, []) }
        } else {
            guard try session.publishObservation(token, kind: kind, payload: payload) else { return (false, []) }
            if kind == "speech.start" {
                providerWork = [providerGeneration: (session.workEpoch, payload["utterance"]!)]
            } else if kind == "speech.barge_in", let captured = providerWork[providerGeneration] {
                providerWork[providerGeneration] = (session.workEpoch, captured.turn)
            }
        }
        try pump()
        return (true, drainFaceActions())
    }
    func fenceSpeech(providerGeneration: String, generation expected: UInt64) throws -> Bool {
        guard generation == expected, let session, let token, providerWork[providerGeneration] != nil else { return false }
        if installedBrowser != nil { cleanup(); return true }
        try session.fenceSpeechWork(token); providerWork[providerGeneration] = nil
        try pump()
        return false
    }
    func stop() throws {
        cleanup()
        log("runtime stopped")
    }
    private func cleanup() {
        #if COGLET_RUNTIME_TEST_HOOKS
        tracePump("cleanup begin active=\(active) generation=\(String(describing: generation)) helper=\(String(describing: helper?.pid))")
        #endif
        installedBrowser?.close(); installedBrowser = nil
        backend?.stop(owner: nil); sink.stop(owner: nil); generation = nil; sink.actions = []; providerWork = [:]
        // Fence native effects first, then persist settled adapter action-outcome receipts
        // while the ADAPTER session is connected. close() cancels pending actions.
        // SDK completion failures kill the session; teardown must still finish.
        if let session {
            do { try backend?.reconcile(session) }
            catch { log("runtime output reconciliation failed; restart required") }
        }
        try? session?.close(); session = nil; token = nil; owner = nil; queued = []
        link?.close(); link = nil
        appConnection = nil; browserConnection = nil; screenConnection = nil; overlayConnection = nil; macOSConnection = nil; macOSResourceGranted = false; backend = nil
        // Graceful helper shutdown: terminate both coglet-hub and cogletd before
        // releasing the supervision lock (no orphaned daemons).
        stopping = true
        custody.requestStop()
        if let workHub {
            workHub.terminate()
        }
        workHub = nil
        workClockRelay?.close(); workClockRelay = nil
        if let helper {
            helper.mcpControl?.revokeActive()
            helper.terminate()
            try? FileManager.default.removeItem(at: root.appendingPathComponent("helper/cogletd.pid"))
        }
        helper = nil
        custody.clearStopped()
        active = false
        #if COGLET_RUNTIME_TEST_HOOKS
        tracePump("cleanup end")
        #endif
        if lockFD >= 0 { _ = flock(lockFD, LOCK_UN); _ = Darwin.close(lockFD); lockFD = -1 }
    }
    #if COGLET_RUNTIME_TEST_HOOKS
    /// Real process-fatal fault: SIGKILL the live helper child. Recovery is
    /// driven only by the exit monitor / socket EOF, never by this hook.
    func killHelper() -> pid_t? {
        guard let pid = helper?.pid else { return nil }
        _ = kill(pid, SIGKILL)
        return pid
    }
    #endif
}

private final class HelperExitRelay: @unchecked Sendable {
    weak var host: RuntimeHost?
}

@MainActor public final class RuntimeHost: ObservableObject {
    @Published public private(set) var state: RuntimeState = .stopped
    @Published public private(set) var errorMessage: String?
    @Published public private(set) var coglets: [InstalledCoglet] = []
    @Published public private(set) var actions: [RuntimeAction] = []
    public let directory: URL
    /// Capture BEFORE asynchronous recognition; lifecycle changes fence old input.
    public private(set) var generation: UInt64 = 0
    public private(set) var isTerminating = false
    public var onAction: ((RuntimeAction) -> Void)?
    /// Invoked synchronously when the runtime faults (helper exit/crash, socket
    /// EOF, guest trap), after output is fenced and before any await: the app
    /// halts active microphone capture. Fires once per running incarnation.
    public var onHelperFault: (() -> Void)?
    public var onStopOutput: (() -> Void)? {
        get { outputStop.callback }
        set { outputStop.callback = newValue }
    }
    private let outputStop: RuntimeOutputStop
    private let output: RuntimeFaceOutput
    private let executor: RuntimeExecutor
    private let custody = RuntimeHelperCustody()
    private var installedBrowserMode = false
    private var polling: Task<Void, Never>?
    // Internal manual-pump mode isolates lifecycle tests from background ticks.
    // Production hosts always keep the default.
    var automaticallyPolls = true
    // Deterministic cancellation at the submission/actor handoff boundary.
    var beforeTranscriptHandoff: (() -> Void)?
    // Controlled native regression barrier; nil in production.
    var beforeBootHandoff: (() async -> Void)?
    var afterBootHandoff: (() async -> Void)?
    private var busy = false
    private var appAdapter: AppSurfaceAdapter?
    private var refreshApp: (() throws -> Void)?
    private var setAppEvents: ((AppSurfaceEventHandler?) -> Void)?
    private var appMailbox: AppSurfaceMailbox?
    private var appIncarnation: UInt64?
    private var browserAttach: (@MainActor (BrowserSurfaceMailbox) -> Void)?
    private var browserMailbox: BrowserSurfaceMailbox?
    private var screenHandler: (any ExtensionSurfaceHandler)?
    private var screenMailbox: ExtensionSurfaceMailbox?
    private var macOSHandler: (any ExtensionSurfaceHandler)?
    private var macOSMailbox: ExtensionSurfaceMailbox?
    private var overlayHandler: (any ExtensionSurfaceHandler)?
    private var overlayMailbox: ExtensionSurfaceMailbox?
    private var activeExtensionOwner: String?
    private var extensionTeardownTask: Task<Void, Never>?
    /// Install before startup. Replacing the native owner retires its whole old
    /// stream, never lends an old callback the successor's observation token.
    public func installAppSurface(_ adapter: AppSurfaceAdapter, refresh: @escaping () throws -> Void,
        events: @escaping (AppSurfaceEventHandler?) -> Void) {
        guard !isTerminating else { return }
        detachAppSurface()
        appAdapter = adapter; refreshApp = refresh; setAppEvents = events
    }
    /// S4a. Install before startup. Each boot gets a FRESH one-incarnation mailbox and
    /// hands it to `attach` (MainActor) BEFORE the runtime starts: the native owner
    /// installs `setHandlers`, routes adapter events to `observe`, and drains
    /// `nextRunnable()` into `BrowserBridgeAdapter.handle`. Retiring the host (stop,
    /// restart, fault, termination) retires the mailbox, which fences in-flight work
    /// and asks the owner to kill/end tasks. Has effect only when the installed
    /// configuration selects the browser catalog; otherwise the mailbox stays idle.
    public func installBrowserSurface(attach: @escaping @MainActor (BrowserSurfaceMailbox) -> Void) {
        guard !isTerminating else { return }
        browserMailbox?.retire(); browserMailbox = nil
        browserAttach = attach
    }
    /// Host-only: the person's Stop on the toolbar closes browser control for the
    /// turn; a new user turn (transcript) reopens it. Exposed so the app can also call
    /// it for a non-speech turn. Never reachable from a coglet.
    public func openBrowserTurn() { browserMailbox?.openTurn() }
    /// Minimal native scheduler endpoint. A task/attempt owns a fresh runtime
    /// stream: preceding guest output cannot be relabelled with its lifetime.
    /// This is capability-authenticated in-process, NOT a Factory network API.
    public func startBrowserTask(taskID: String, attempt: UInt64) async throws -> BrowserTaskLifetime {
        guard !isTerminating, !busy, browserAttach != nil, !taskID.isEmpty,
              taskID.utf8.count <= 128, attempt > 0 else { throw BrowserSurfaceMailboxError.unavailable }
        guard state == .stopped else { throw BrowserSurfaceMailboxError.unavailable }
        scheduledBrowserTask = (taskID, attempt)
        defer { scheduledBrowserLifetime = nil }
        await boot(localReset: false)
        guard state == .running, let browserMailbox else { throw BrowserSurfaceMailboxError.unavailable }
        guard let lifetime = scheduledBrowserLifetime, browserMailbox.taskLifetime === lifetime,
              lifetime.schedulerTaskID == taskID, lifetime.attempt == attempt else { throw BrowserSurfaceMailboxError.unavailable }
        try browserMailbox.admitTaskInput(lifetime)
        return lifetime
    }
    private var scheduledBrowserTask: (id: String, attempt: UInt64)?
    private var scheduledBrowserLifetime: BrowserTaskLifetime?

    /// Only the trusted native scheduler receives this nonserializable handle.
    /// Terminal receipt submission revokes immediately; acknowledgement remains
    /// pending until the real native adapter has acknowledged task.end. Replays
    /// never call cleanup twice. Unknown/foreign/runtime-stale handles are refused.
    public func endBrowserTasks(_ lifetime: BrowserTaskLifetime) -> BrowserTaskCleanupStatus {
        guard let browserMailbox else { return .rejected }
        return browserMailbox.terminal(lifetime)
    }

    /// Scheduled task input does not create a new local speech turn. The exact
    /// issued lifetime must still own this stream, before and after actor awaits.
    public func submitBrowserTaskTranscript(_ text: String, lifetime: BrowserTaskLifetime) async throws {
        guard !isTerminating, state == .running, !busy, let browserMailbox,
              browserMailbox.taskLifetime === lifetime else { throw BrowserSurfaceMailboxError.unavailable }
        try browserMailbox.admitTaskInput(lifetime)
        let expected = generation, outputEpoch = output.epoch
        beforeTranscriptHandoff?()
        do {
            try refreshAppSurface()
            let received = try await executor.transcript(text, generation: expected, outputEpoch: outputEpoch, browserLifetime: lifetime)
            if generation == expected, lifetime.isInputCurrent { deliver(received) }
        } catch {
            if generation == expected { haltForFault(); detachAppSurface(); try? await executor.stop(); fail(error) }
            throw error
        }
    }
    public func installScreenSurface(_ handler: any ExtensionSurfaceHandler) {
        guard !isTerminating else { return }
        detachExtensionSurfaces()
        screenHandler = handler
    }
    public func installOverlaySurface(_ handler: any ExtensionSurfaceHandler) {
        guard !isTerminating else { return }
        detachExtensionSurfaces()
        overlayHandler = handler
    }
    public func installMacOSSurface(_ handler: any ExtensionSurfaceHandler) {
        guard !isTerminating else { return }
        detachExtensionSurfaces()
        macOSHandler = handler
    }
    private func detachAppSurface() {
        custody.fenceBrowser()
        installedBrowserMode = false
        appMailbox?.retire(); setAppEvents?(nil); appMailbox = nil; appIncarnation = nil
        browserMailbox?.retire(); browserMailbox = nil
        detachExtensionSurfaces()
    }
    private func detachExtensionSurfaces() {
        screenMailbox?.retire(); screenMailbox = nil
        overlayMailbox?.retire(); overlayMailbox = nil
        macOSMailbox?.retire(); macOSMailbox = nil
        let owner = activeExtensionOwner; activeExtensionOwner = nil
        let screen = screenHandler, overlay = overlayHandler, macOS = macOSHandler
        let previous = extensionTeardownTask
        extensionTeardownTask = Task { @MainActor in
            await previous?.value
            await screen?.attachEvents(nil)
            await overlay?.attachEvents(nil)
            await macOS?.attachEvents(nil)
            if let owner {
                await screen?.releaseResource(owner: owner)
                await overlay?.releaseResource(owner: owner)
                await macOS?.releaseResource(owner: owner)
            }
        }
    }
    private func refreshAppSurface() throws {
        guard !isTerminating else { return }
        guard let appMailbox, let appIncarnation, let appAdapter else { return }
        for ticket in appMailbox.queuedCommands() { appMailbox.execute(ticket, adapter: appAdapter) }
        // Commands may synchronously mutate the actual UI. Refresh before the
        // actor reconciles their receipts or services another immutable read.
        try refreshApp?()
        try appMailbox.publish(appAdapter.capture(), incarnation: appIncarnation)
    }
    private func refreshExtensionSurfaces() async {
        guard !isTerminating, let owner = activeExtensionOwner else { return }
        if let screenHandler, let screenMailbox {
            for ticket in screenMailbox.queuedTickets() { screenMailbox.execute(screenHandler, ticket: ticket) }
            if let snaps = try? await screenHandler.captureReadSnapshot(owner: owner) {
                screenMailbox.updateSnapshots(snaps)
            }
        }
        if let overlayHandler, let overlayMailbox {
            for ticket in overlayMailbox.queuedTickets() { overlayMailbox.execute(overlayHandler, ticket: ticket) }
            if let snaps = try? await overlayHandler.captureReadSnapshot(owner: owner) {
                overlayMailbox.updateSnapshots(snaps)
            }
        }
        if let macOSHandler, let macOSMailbox {
            for ticket in macOSMailbox.queuedTickets() { macOSMailbox.execute(macOSHandler, ticket: ticket) }
            if let snaps = try? await macOSHandler.captureReadSnapshot(owner: owner) {
                macOSMailbox.updateSnapshots(snaps)
            }
        }
    }
    public init(directory: URL = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support/Softmax/runtime", isDirectory: true)) {
        self.directory = directory
        let stop = RuntimeOutputStop(); outputStop = stop
        let output = RuntimeFaceOutput { stop.stop() }; self.output = output
        let relay = HelperExitRelay(); exitRelay = relay
        executor = RuntimeExecutor(root: directory, output: output, custody: custody) { pid in
            Task { @MainActor in await relay.host?.helperExited(pid) }
        }
        relay.host = self
    }
    private let exitRelay: HelperExitRelay
    /// Fault containment: a helper exit/crash this host did not request halts
    /// speech/overlays immediately, then reaps the helper and reports `error`.
    /// There is NO automatic relaunch; only explicit Restart reconciles.
    func helperExited(_ pid: pid_t) async {
        guard !isTerminating else { return }
        guard custody.isUnexpectedExit(pid) else { return }
        // No executor await before the native off-switch: it may be busy.
        haltForFault()
        generation &+= 1
        detachAppSurface()
        polling?.cancel(); polling = nil
        fail(HostFailure("Runtime helper exited unexpectedly; use Restart runtime"))
        try? await executor.stop()
    }
    /// Native Settings uses this only for the currently running app generation.
    public func mcpControl() -> RuntimeMCPControl? {
        guard state == .running, !busy, !isTerminating else { return nil }
        return custody.currentMCPControl()
    }

    public func start() async { await boot(localReset: false) }
    /// Explicit finite installed composition. The native app must authenticate
    /// its current BrowserBridgeService before invoking this entry and attach
    /// that SAME incarnation in the callback. This is not enrollment, consent,
    /// or adoption of an existing provider socket. Ordinary start() still refuses
    /// browser-work installations until the app selects this installed mode.
    public func startInstalledBrowser(configURL: URL, browserDirectory: URL, bootstrap: RuntimeBrowserBootstrap,
                                      attach: @MainActor (BrowserSurfaceMailbox) throws -> Void) async {
        guard !busy, !isTerminating, state != .running else { return }
        busy = true; defer { busy = false }
        generation &+= 1; let expected = generation
        do {
            try custody.beginBrowserStart()
            installedBrowserMode = true
            let mailbox = try await executor.prepareInstalledBrowser(configURL: configURL, browserDirectory: browserDirectory,
                bootstrap: bootstrap, generation: expected)
            guard !isTerminating, installedBrowserMode, generation == expected else { throw HostFailure("Browser startup superseded") }
            browserMailbox = mailbox
            try attach(mailbox)
            let installed = try await executor.finishInstalledBrowser(browserDirectory: browserDirectory, generation: expected)
            guard !isTerminating, installedBrowserMode, generation == expected else { throw HostFailure("Browser startup superseded") }
            coglets = installed; state = .running; errorMessage = nil; faultHalted = false
            polling = Task { [weak self] in
                while !Task.isCancelled {
                    do { try await Task.sleep(for: .milliseconds(25)) } catch { return }
                    guard let self else { return }; await self.poll()
                }
            }
        } catch {
            detachAppSurface(); try? await executor.stop()
            if !isTerminating, generation == expected { fail(HostFailure("Installed browser startup refused")) }
        }
    }
    /// Native selection Stop must fence even while startup is suspended on the executor.
    /// Reuse the same custody lock as child creation; a late spawn is refused.
    public func fenceInstalledBrowser() {
        guard installedBrowserMode else { return }
        detachAppSurface(); cancelOutput(); polling?.cancel(); polling = nil
    }
    /// Original installed media/administrator APIs are native-only and pinned to
    /// the exact running generation. Neither polling nor setup makes a decision.
    public func sendBrowserMedia(_ command: RuntimeBrowserMediaCommand, generation expected: UInt64) async throws {
        guard installedBrowserMode, !isTerminating, !busy, state == .running, generation == expected else { throw HostFailure("Original browser media unavailable") }
        do {
            try await executor.browserMedia(command, generation: expected)
            guard generation == expected, installedBrowserMode else { throw HostFailure("Original browser media retired") }
        }
        catch { await installedBrowserFailed(expected); throw HostFailure("Original browser media refused") }
    }
    public func receiveBrowserMedia(generation expected: UInt64) async throws -> String? {
        guard installedBrowserMode, !isTerminating, !busy, state == .running, generation == expected else { throw HostFailure("Original browser media unavailable") }
        do {
            let result = try await executor.browserReceiveMedia(generation: expected)
            guard generation == expected, installedBrowserMode else { throw HostFailure("Original browser media retired") }
            return result
        } catch { await installedBrowserFailed(expected); throw HostFailure("Original browser media refused") }
    }
    public func pendingBrowserDecisions(generation expected: UInt64) async throws -> RuntimeBrowserPendingDecisions {
        guard installedBrowserMode, !isTerminating, !busy, state == .running, generation == expected else { throw HostFailure("Original browser administrator unavailable") }
        do {
            let result = try await executor.browserPendingDecisions(generation: expected)
            guard generation == expected, installedBrowserMode else { throw HostFailure("Original browser administrator retired") }
            return result
        } catch { await installedBrowserFailed(expected); throw HostFailure("Original browser administrator refused") }
    }
    public func decideBrowser(_ decision: RuntimeBrowserDecision, request: String, allow: Bool, generation expected: UInt64) async throws {
        guard installedBrowserMode, !isTerminating, !busy, state == .running, generation == expected else { throw HostFailure("Original browser administrator unavailable") }
        do {
            try await executor.browserDecide(decision, request: request, allow: allow, generation: expected)
            guard generation == expected, installedBrowserMode else { throw HostFailure("Original browser administrator retired") }
        } catch { await installedBrowserFailed(expected); throw HostFailure("Original browser administrator refused") }
    }
    private func installedBrowserFailed(_ expected: UInt64) async {
        guard generation == expected else { return }
        detachAppSurface(); haltForFault(); try? await executor.stop()
        if generation == expected { fail(HostFailure("Original installed browser retired; explicit restart required")) }
    }
    public func restart() async {
        guard !busy, !isTerminating else { return }
        busy = true; generation &+= 1; state = .stopped
        detachAppSurface()
        cancelOutput()
        polling?.cancel(); polling = nil
        try? await executor.stop()
        await extensionTeardownTask?.value
        busy = false
        guard !isTerminating else { return }
        await boot(localReset: true)
    }
    private func boot(localReset: Bool) async {
        guard !busy, !isTerminating else { return }; busy = true; defer { busy = false }
        generation &+= 1
        let expected = generation
        await extensionTeardownTask?.value
        guard !isTerminating, generation == expected else { return }
        do {
            let mailbox = appAdapter.map { _ in AppSurfaceMailbox() }
            appMailbox = mailbox
            let browser = browserAttach.map { _ in BrowserSurfaceMailbox(schedulerTaskID: scheduledBrowserTask?.id, attempt: scheduledBrowserTask?.attempt ?? 1) }
            browserMailbox = browser
            if scheduledBrowserTask != nil { scheduledBrowserLifetime = browser?.taskLifetime }
            if let browser { browserAttach?(browser) }
            let nextScreenMailbox = screenHandler.map { _ in ExtensionSurfaceMailbox() }
            screenMailbox = nextScreenMailbox
            let nextOverlayMailbox = overlayHandler.map { _ in ExtensionSurfaceMailbox() }
            overlayMailbox = nextOverlayMailbox
            let nextMacOSMailbox = macOSHandler.map { _ in ExtensionSurfaceMailbox() }
            macOSMailbox = nextMacOSMailbox
            // Native capture failures do not break legacy built-in-only hosts;
            // the control owner refuses app/extension startup when required.
            let capture: AppSurfaceCapture?
            do { try refreshApp?(); capture = try appAdapter?.capture() } catch { capture = nil }
            let configURL = directory.appendingPathComponent("runtime.json")
            let ownerID: String = (try? Data(contentsOf: configURL))
                .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
                .flatMap { $0["setup"] as? [String: Any] }
                .flatMap { $0["manifest"] as? [String: Any] }
                .flatMap { $0["id"] as? String } ?? ""
            let screenSnapshots = (try? await screenHandler?.captureReadSnapshot(owner: ownerID)) ?? [:]
            let overlaySnapshots = (try? await overlayHandler?.captureReadSnapshot(owner: ownerID)) ?? [:]
            let wantsMacOS = (try? Data(contentsOf: configURL)).flatMap {
                try? RuntimeSurfaceProvision(configuration: $0).enablesMacOS
            } ?? false
            let macOSSnapshots = wantsMacOS ? ((try? await macOSHandler?.captureReadSnapshot(owner: ownerID)) ?? [:]) : [:]
            await beforeBootHandoff?()
            guard !isTerminating, generation == expected else { return }
            let installed = try await executor.start(localReset: localReset, generation: expected,
                appMailbox: mailbox, appCapture: capture,
                browserMailbox: browser, requireFreshTaskStream: scheduledBrowserTask != nil,
                screenHandler: screenHandler, screenMailbox: nextScreenMailbox, screenSnapshots: screenSnapshots,
                overlayHandler: overlayHandler, overlayMailbox: nextOverlayMailbox, overlaySnapshots: overlaySnapshots,
                macOSHandler: macOSHandler, macOSMailbox: nextMacOSMailbox, macOSSnapshots: macOSSnapshots)
            await afterBootHandoff?()
            guard !isTerminating, generation == expected else { return }
            coglets = installed
            let source = await executor.appSource(generation: expected)
            let extSources = await executor.extensionSources(generation: expected)
            guard !isTerminating, generation == expected else { return }
            if let source, let mailbox {
                appIncarnation = source.incarnation
                // The synchronous native subscription captures this incarnation's
                // mailbox only. Encoding/copy failure permanently fences it.
                setAppEvents?({ [mailbox] operation, payload in
                    do { try mailbox.observe(operation: operation, payload: payload) }
                    catch { mailbox.retire() }
                })
                try refreshAppSurface()
            } else { appMailbox = nil }
            if let installedID = installed.first?.id, (extSources.screen || extSources.overlay || extSources.macOS) {
                activeExtensionOwner = installedID
                if extSources.screen, let screenHandler, let nextScreenMailbox {
                    try await screenHandler.acquireResource(owner: installedID)
                    await screenHandler.attachEvents { [nextScreenMailbox] operation, payload in
                        do { try nextScreenMailbox.observe(operation: operation, payload: payload) }
                        catch { nextScreenMailbox.retire() }
                    }
                } else { screenMailbox = nil }
                if extSources.overlay, let overlayHandler, let nextOverlayMailbox {
                    if extSources.overlayResource {
                        try await overlayHandler.acquireResource(owner: installedID)
                    }
                    await overlayHandler.attachEvents { [nextOverlayMailbox] operation, payload in
                        do { try nextOverlayMailbox.observe(operation: operation, payload: payload) }
                        catch { nextOverlayMailbox.retire() }
                    }
                } else { overlayMailbox = nil }
                if extSources.macOS, let macOSHandler, let nextMacOSMailbox {
                    if extSources.macOSResource {
                        try await macOSHandler.acquireResource(owner: installedID)
                    }
                    await macOSHandler.attachEvents { [nextMacOSMailbox] operation, payload in
                        do { try nextMacOSMailbox.observe(operation: operation, payload: payload) }
                        catch { nextMacOSMailbox.retire() }
                    }
                } else { macOSMailbox = nil }
                await refreshExtensionSurfaces()
            } else {
                screenMailbox = nil; overlayMailbox = nil; macOSMailbox = nil
            }
            if source != nil || extSources.screen || extSources.overlay || extSources.macOS {
                try await executor.finishAppStartup(generation: expected)
                guard !isTerminating, generation == expected else { return }
            }
            state = .running; errorMessage = nil; faultHalted = false
            if automaticallyPolls {
                #if COGLET_RUNTIME_TEST_HOOKS
                let pollInterval = healthPollIntervalForTesting
                #else
                let pollInterval: Duration = .milliseconds(100)
                #endif
                polling = Task { [weak self] in
                    while !Task.isCancelled {
                        try? await Task.sleep(for: pollInterval)
                        guard !Task.isCancelled, let self else { return }
                        await self.poll()
                    }
                }
            }
        } catch {
            detachAppSurface()
            try? await executor.stop()
            guard !isTerminating, generation == expected else { return }
            fail(error)
        }
    }
    /// True while a start/restart/stop is in flight.
    public var isTransitioning: Bool { busy }
    /// Synchronous irreversible input/output and app-stream fence. This must
    /// precede callbacks and awaits, including when boot currently owns busy.
    public func beginTermination() {
        guard !isTerminating else { return }
        isTerminating = true; generation &+= 1
        custody.beginTermination()
        output.terminate()
        detachAppSurface()
        polling?.cancel(); polling = nil
    }
    /// Called before replying to AppKit (including the timeout path). Normally
    /// actor cleanup has already sent SIGTERM and reaped; otherwise kill/reap
    /// independently of that actor. No child can spawn after this fence.
    public func finishTermination() { custody.finishTermination() }
    /// OS termination: let an in-flight transition finish (the caller bounds
    /// the wait), then close. `stop()` alone ignores a request made while busy.
    public func stopForTermination() async {
        beginTermination()
        while busy {
            do { try await Task.sleep(for: .milliseconds(10)) } catch { return }
        }
        await stop()
    }
    public func stop() async {
        detachAppSurface() // even while an asynchronous boot still owns `busy`
        guard !busy else { return }; busy = true; defer { busy = false }
        generation &+= 1
        polling?.cancel(); polling = nil
        cancelOutput()
        do { try await executor.stop(); await extensionTeardownTask?.value; state = .stopped; coglets = coglets.map { .init(id: $0.id, version: $0.version, status: .stopped) } }
        catch { await extensionTeardownTask?.value; fail(error) }
    }
    public func submitTranscript(_ text: String, generation expected: UInt64) async {
        guard !isTerminating, state == .running, !busy, generation == expected else { return }
        let outputEpoch = output.epoch
        if browserMailbox?.schedulerBound == true {
            // Supersede/clean the scheduled attempt, but never let delayed
            // output from its provisioned stream borrow a local turn's token.
            browserMailbox?.openTurn()
            return
        }
        // An installed stream is bound to ONE original lifetime. Replacing the
        // mailbox turn would kill it before its first ordinary observation.
        if !installedBrowserMode { browserMailbox?.openTurn() }
        beforeTranscriptHandoff?()
        do {
            try refreshAppSurface()
            await refreshExtensionSurfaces()
            let received = try await executor.transcript(text, generation: expected, outputEpoch: outputEpoch)
            if generation == expected { deliver(received) }
        } catch { if generation == expected { haltForFault(); detachAppSurface(); try? await executor.stop(); fail(error) } }
    }
    /// Uses the installed SDK operation/grant set; missing speech.session/work
    /// support is unavailable, never permission for a direct native executor.
    public func submitSpeechObservation(kind: String, payload: CBORValue, providerGeneration: String, generation expected: UInt64) async -> Bool {
        guard !isTerminating, state == .running, !busy, generation == expected else { return false }
        let epoch = output.epoch
        do {
            try refreshAppSurface()
            await refreshExtensionSurfaces()
            let (accepted, received) = try await executor.speechObservation(kind: kind, payload: payload, providerGeneration: providerGeneration,
                generation: expected, outputEpoch: epoch)
            guard generation == expected else { return false }
            deliver(received); return accepted
        } catch { return false }
    }
    public func fenceSpeech(providerGeneration: String, generation expected: UInt64) async {
        guard generation == expected, state == .running, !isTerminating else { return }
        do {
            if try await executor.fenceSpeech(providerGeneration: providerGeneration, generation: expected), generation == expected {
                generation &+= 1; polling?.cancel(); polling = nil
                detachAppSurface(); cancelOutput(); state = .stopped
                coglets = coglets.map { .init(id: $0.id, version: $0.version, status: .stopped) }
            }
        }
        catch { if generation == expected { try? await executor.stop(); fail(error) } }
    }
    public func poll() async {
        guard !isTerminating, state == .running, !busy else { return }
        let expected = generation
        do {
            try refreshAppSurface()
            await refreshExtensionSurfaces()
            let received = try await executor.tick(generation: expected)
            if generation == expected { deliver(received) }
        } catch { if generation == expected { haltForFault(); detachAppSurface(); try? await executor.stop(); fail(error) } }
    }
    private func deliver(_ received: [RuntimeAction]) {
        guard !isTerminating else { return }
        for action in received where output.isLive(action) {
            guard DispatchTime.now().uptimeNanoseconds / 1000 < action.deadline else {
                complete(action, error: "deadline_exceeded"); continue
            }
            actions.append(action); if actions.count > 128 { actions.removeFirst() }
            if let onAction { onAction(action) } else { complete(action, error: "unavailable") }
        }
    }
    /// Called only by the native renderer, never on synthesis completion alone.
    public func complete(_ action: RuntimeAction, error: String? = nil) { output.complete(action, error: error) }
    /// Synchronous local off-switch; SDK reconciliation follows on its actor.
    public func cancelOutput() { output.suspend() }
    /// Every runtime fault (helper exit, socket EOF, guest trap) stops speech,
    /// overlays and microphone capture exactly once per running incarnation.
    private var faultHalted = false
    private func haltForFault() {
        cancelOutput()
        guard !faultHalted else { return }
        faultHalted = true
        onHelperFault?()
    }
    private func fail(_ error: any Swift.Error) {
        detachAppSurface()
        haltForFault()
        state = .error; errorMessage = String(describing: error)
        coglets = coglets.map { .init(id: $0.id, version: $0.version, status: .error) }
        polling?.cancel(); polling = nil
    }
    #if COGLET_RUNTIME_TEST_HOOKS
    private var healthPollIntervalForTesting: Duration = .milliseconds(100)
    func configureTimingForTesting(
        helperReadyPollMicroseconds: useconds_t = 10_000,
        settledMaxWait: TimeInterval = 5,
        settledPollMicroseconds: useconds_t = 2_000,
        healthPollInterval: Duration = .milliseconds(100)
    ) async {
        healthPollIntervalForTesting = healthPollInterval
        await executor.setTimingForTesting(.init(
            helperReadyPollMicroseconds: helperReadyPollMicroseconds,
            settledMaxWait: settledMaxWait,
            settledPollMicroseconds: settledPollMicroseconds,
            healthPollInterval: healthPollInterval
        ))
    }
    /// Trusted proof supervisor only. Normal signed app builds have no sampler.
    public func configurePeerClockSamplerForTesting(_ sampler: (@Sendable () throws -> RuntimePeerClockSample)?) async {
        await executor.setPeerClockSampler(sampler)
    }
    public func diagnosticsForTesting() async -> [String] { await executor.diagnosticsForTesting() }
    func blockExecutorForTesting(entered: DispatchSemaphore, release: DispatchSemaphore) async {
        await executor.blockForTesting(entered: entered, release: release)
    }
    /// SIGKILL the live `cogletd` child (a real process-fatal fault).
    @discardableResult public func killHelperForTesting() async -> pid_t? { await executor.killHelper() }
    public func helperPIDForTesting() async -> pid_t? { await executor.helperPID }
    #endif
}

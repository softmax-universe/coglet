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
    let ticket = UUID()
    init(action: CBORValue, epoch: UInt64) {
        capability = action["capability"]!.hostText!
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
}
private extension CBORValue {
    var hostText: String? { if case .text(let value) = self { value } else { nil } }
}

private struct HostFailure: Swift.Error, CustomStringConvertible {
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
    private var source: DispatchSourceProcess?
    private var reaped = false
    private let lock = NSLock()
    private init(pid: pid_t) { self.pid = pid }

    static func executable() throws -> URL {
        #if COGLET_RUNTIME_TEST_HOOKS
        if let path = ProcessInfo.processInfo.environment["COGLET_RUNTIME_HELPER"] { return URL(fileURLWithPath: path) }
        #endif
        let bundled = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/cogletd")
        guard FileManager.default.isExecutableFile(atPath: bundled.path) else { throw HostFailure("Bundled runtime helper missing") }
        return bundled
    }

    /// Spawn with the inherited supervision lock as fd 3 (so an orphaned helper
    /// keeps the directory fenced) and every other descriptor closed.
    static func spawn(executable: URL, arguments: [String], root: URL, log: URL, lockFD: Int32,
                      onExit: @escaping @Sendable (pid_t) -> Void) throws -> RuntimeHelperProcess {
        var actions: posix_spawn_file_actions_t? = nil
        var attributes: posix_spawnattr_t? = nil
        guard posix_spawn_file_actions_init(&actions) == 0 else { throw HostFailure("helper spawn setup failed") }
        defer { posix_spawn_file_actions_destroy(&actions) }
        guard posix_spawnattr_init(&attributes) == 0 else { throw HostFailure("helper spawn setup failed") }
        defer { posix_spawnattr_destroy(&attributes) }
        // Close every descriptor not named below; reset signal dispositions; own
        // process group so terminal job control never targets the helper.
        let flags = Int16(POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETPGROUP)
        posix_spawnattr_setflags(&attributes, flags)
        var none = sigset_t(); sigemptyset(&none); posix_spawnattr_setsigmask(&attributes, &none)
        var all = sigset_t(); sigfillset(&all); posix_spawnattr_setsigdefault(&attributes, &all)
        posix_spawnattr_setpgroup(&attributes, 0)
        posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0)
        posix_spawn_file_actions_addopen(&actions, 1, log.path, O_WRONLY | O_APPEND | O_CREAT, 0o600)
        posix_spawn_file_actions_adddup2(&actions, 1, 2)
        posix_spawn_file_actions_adddup2(&actions, lockFD, 3)
        posix_spawn_file_actions_addchdir_np(&actions, root.path)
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
        let helper = RuntimeHelperProcess(pid: pid)
        let source = DispatchSource.makeProcessSource(identifier: pid, eventMask: .exit, queue: .global(qos: .userInitiated))
        source.setEventHandler { onExit(pid) }
        helper.source = source
        source.resume()
        return helper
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
    /// SIGTERM -> bounded wait -> SIGKILL. Always reaps; never leaves an orphan.
    func terminate(grace: TimeInterval = 2) {
        lock.lock(); defer { lock.unlock() }
        source?.cancel(); source = nil
        guard isAliveLocked() else { return }
        _ = kill(pid, SIGTERM)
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
/// must reap the child even if that actor is blocked in startup or socket work.
/// The same lock serializes spawn with the irreversible termination latch, so
/// a late actor handoff cannot create a child after the final reap.
private final class RuntimeHelperCustody: @unchecked Sendable {
    private let lock = NSLock()
    private var child: RuntimeHelperProcess?
    private var terminating = false
    private var stopping = false
    func spawn(_ create: () throws -> RuntimeHelperProcess) throws -> RuntimeHelperProcess {
        lock.lock(); defer { lock.unlock() }
        guard !terminating else { throw HostFailure("Runtime is terminating") }
        let helper = try create()
        child = helper; stopping = false
        return helper
    }
    func requestStop() {
        lock.lock(); defer { lock.unlock() }
        stopping = true
    }
    func isUnexpectedExit(_ pid: pid_t) -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard !terminating, !stopping, let child, child.pid == pid else { return false }
        // NOTE_EXIT is authoritative; reap here rather than relying on a single
        // WNOHANG check, which can race the kernel's waitable-child transition.
        child.terminate(grace: 0)
        return true
    }
    func beginTermination() {
        lock.lock(); defer { lock.unlock() }
        terminating = true
    }
    func finishTermination() {
        lock.lock(); defer { lock.unlock() }
        terminating = true
        child?.terminate(grace: 0)
        child = nil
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
    private let onHelperExit: @Sendable (pid_t) -> Void
    private let custody: RuntimeHelperCustody
    private var stopping = false
    private var session: SurfaceSession?
    private let sink: PendingFaceSink
    private var backend: RuntimeSurfaceBackend?
    private var appConnection: AppSurfaceConnection?
    private var browserConnection: BrowserSurfaceConnection?
    private var owner: String?
    private var token: NativeObservationToken?
    private var queued: [[UInt8]] = []
    private var lockFD: Int32 = -1
    private var active = false
    private var generation: UInt64?
    #if COGLET_RUNTIME_TEST_HOOKS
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
    /// Translate the unchanged installed runtime.json into the daemon's service
    /// arguments: identical WAL, setup, native schedule, profile and catalog pin.
    private func launchHelper(binding: URL, config: [String: Any], wal: String, profile: SurfaceContractProfile) throws {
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
            socketDirectory = URL(fileURLWithPath: "/tmp/cogletd-\(getuid())-\(String(hash, radix: 16))")
        }
        let socket = socketDirectory.appendingPathComponent("s")
        try? fm.removeItem(at: socket) // we hold host.lock: any socket here is stale
        guard var setup = config["setup"] as? [String: Any] else { throw HostFailure("Invalid installed runtime configuration") }
        if let schedule = config["native_schedule"] { setup["native_schedule"] = schedule }
        let setupURL = root.appendingPathComponent("helper/setup.json")
        try writePrivate(try JSONSerialization.data(withJSONObject: setup, options: [.sortedKeys]), setupURL)
        var arguments = ["--surface-service-socket", socket.path, binding.path, String(getuid()), wal, setupURL.path]
        if let selected = setup["contract_profile"] as? String { arguments += ["--contract-profile", selected] }
        if let catalog = config["trusted_extension_catalog"] as? [String: Any] {
            guard let json = catalog["json"] as? String, let pin = catalog["sha256"] as? String, catalog.count == 2 else {
                throw HostFailure("Invalid trusted extension catalog configuration")
            }
            let catalogURL = root.appendingPathComponent("helper/catalog.json")
            try writePrivate(Data(json.utf8), catalogURL)
            arguments += ["--trusted-extension-catalog", catalogURL.path, pin]
        }
        stopping = false
        let child = try custody.spawn {
            try RuntimeHelperProcess.spawn(executable: try RuntimeHelperProcess.executable(), arguments: arguments,
                root: root, log: root.appendingPathComponent("logs/cogletd.log"), lockFD: lockFD, onExit: onHelperExit)
        }
        helper = child
        try? writePrivate(Data("\(child.pid)\n".utf8), root.appendingPathComponent("helper/cogletd.pid"))
        #if COGLET_RUNTIME_TEST_HOOKS
        tracePump("helper spawned pid=\(child.pid)")
        #endif
        let deadline = Date().addingTimeInterval(30)
        while true {
            guard child.isAlive else { throw HostFailure("Runtime helper exited during startup; see runtime log") }
            if let connected = try? RuntimeHelperLink(socket: socket.path, profile: profile) { link = connected; return }
            guard Date() < deadline else { throw HostFailure("Runtime helper did not become ready") }
            usleep(10_000)
        }
    }
    func start(localReset: Bool, generation: UInt64, appMailbox: AppSurfaceMailbox? = nil,
               appCapture: AppSurfaceCapture? = nil, browserMailbox: BrowserSurfaceMailbox? = nil,
               requireFreshTaskStream: Bool = false) throws -> [InstalledCoglet] {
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
            guard !provision.enablesApp || (appMailbox != nil && appCapture != nil) else {
                throw HostFailure("App surface native owner not installed")
            }
            guard !provision.enablesBrowser || browserMailbox != nil else {
                throw HostFailure("Browser surface native owner not installed")
            }
            let operationNames = provision.operationNames, operations = provision.operations
            let composite = RuntimeSurfaceBackend(face: sink, mailbox: provision.enablesApp ? appMailbox : nil,
                browser: provision.enablesBrowser ? browserMailbox : nil)
            backend = composite
            try launchHelper(binding: root.appendingPathComponent("binding.json"), config: config, wal: wal, profile: provision.profile)
            active = true
            let ledgerDir = root.appendingPathComponent("surface")
            // Provisioning is an explicit installer operation, never inferred from
            // missing history at launch (including loss of the whole directory).
            let store = try FileSurfaceLedger(directory: ledgerDir, newIdentity: false)
            let resources = provision.resources
            let clock: () -> UInt64 = { DispatchTime.now().uptimeNanoseconds / 1_000 }
            let grant = EffectiveSurfaceGrant(coglet: id, operations: operationNames, resources: resources, expires: now() + 86_400_000_000)
            func makeSession() throws -> SurfaceSession {
                try SurfaceSession(identity: identity, boundCoglets: [id], operations: operations, store: store,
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
                    operations: operations, capture: appCapture)
            }
            if provision.enablesBrowser, let browserMailbox {
                browserConnection = try BrowserSurfaceConnection(session: surface, mailbox: browserMailbox, grant: grant,
                    operations: operations)
            }
            sink.output.resume()
            self.generation = generation
            // An app-enabled guest must not see caps/grants or copied private
            // state before MainActor attaches this exact native listener and
            // publishes its post-attachment baseline. Legacy speech is unchanged.
            if appConnection == nil {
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
        guard let surface = session, let link else { return }
        try appConnection?.validate(surface); try browserConnection?.validate(surface)
        try backend?.reconcile(surface)
        try appConnection?.publishEvents(surface); try browserConnection?.publishEvents(surface)
        for iteration in 0..<128 {
            try appConnection?.validate(surface); try browserConnection?.validate(surface)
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
            if let raw = try link.receive() {
                #if COGLET_RUNTIME_TEST_HOOKS
                traceFrame("received", raw)
                #endif
                try appConnection?.validate(surface); try browserConnection?.validate(surface)
                try surface.receive(raw)
                try appConnection?.validate(surface); try browserConnection?.validate(surface)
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
    /// Over the helper socket guest output is asynchronous. After delivering an
    /// observation, pump until output arrives and the link goes quiet (bounded).
    private func pumpSettled(maxWait: TimeInterval = 5) throws {
        let before = sink.actions.count
        let deadline = Date().addingTimeInterval(maxWait)
        try pump()
        while sink.actions.count == before, Date() < deadline {
            usleep(2_000)
            try pump()
        }
        try pump()
    }
    func tick(generation expected: UInt64) throws -> [RuntimeAction] {
        guard generation == expected, let surface = session else { return [] }
        do {
            try pump()
            // No in-session renewal: local grants are finite. A healthy start or
            // explicit Restart issues the configured lease; neither expands policy.
            try surface.tick(); try pump()
            let result = sink.actions; sink.actions = []; return result
        } catch { cleanup(); log("runtime fault; restart required"); throw error }
    }
    func appSource(generation expected: UInt64) -> (incarnation: UInt64, epoch: UInt64)? {
        guard generation == expected, let appConnection else { return nil }
        return (appConnection.incarnation, appConnection.epoch)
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
            try pumpSettled()
            let actions = sink.actions; sink.actions = []; return actions
        } catch { cleanup(); log("runtime speech delivery fault"); throw error }
    }
    func stop() throws {
        cleanup()
        log("runtime stopped")
    }
    private func cleanup() {
        #if COGLET_RUNTIME_TEST_HOOKS
        tracePump("cleanup begin active=\(active) generation=\(String(describing: generation)) helper=\(String(describing: helper?.pid))")
        #endif
        backend?.stop(owner: nil); sink.stop(owner: nil); generation = nil; sink.actions = []
        // Fence native effects first, then persist settled BACK CHANNEL receipts
        // while the ADAPTER session is connected. close() cancels pending actions.
        // SDK completion failures kill the session; teardown must still finish.
        if let session {
            do { try backend?.reconcile(session) }
            catch { log("runtime output reconciliation failed; restart required") }
        }
        try? session?.close(); session = nil; token = nil; owner = nil; queued = []
        link?.close(); link = nil
        appConnection = nil; browserConnection = nil; backend = nil
        // Graceful helper shutdown: SIGTERM -> bounded wait -> SIGKILL, reaped
        // before the supervision lock is released (no orphaned daemon).
        stopping = true
        custody.requestStop()
        if let helper {
            helper.terminate()
            try? FileManager.default.removeItem(at: root.appendingPathComponent("helper/cogletd.pid"))
        }
        helper = nil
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
    private func detachAppSurface() {
        appMailbox?.retire(); setAppEvents?(nil); appMailbox = nil; appIncarnation = nil
        browserMailbox?.retire(); browserMailbox = nil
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
    public func start() async { await boot(localReset: false) }
    public func restart() async {
        guard !busy, !isTerminating else { return }
        busy = true; generation &+= 1; state = .stopped
        detachAppSurface()
        cancelOutput()
        polling?.cancel(); polling = nil
        try? await executor.stop()
        busy = false
        guard !isTerminating else { return }
        await boot(localReset: true)
    }
    private func boot(localReset: Bool) async {
        guard !busy, !isTerminating else { return }; busy = true; defer { busy = false }
        generation &+= 1
        let expected = generation
        do {
            let mailbox = appAdapter.map { _ in AppSurfaceMailbox() }
            appMailbox = mailbox
            let browser = browserAttach.map { _ in BrowserSurfaceMailbox(schedulerTaskID: scheduledBrowserTask?.id, attempt: scheduledBrowserTask?.attempt ?? 1) }
            browserMailbox = browser
            if scheduledBrowserTask != nil { scheduledBrowserLifetime = browser?.taskLifetime }
            if let browser { browserAttach?(browser) }
            // Native capture failures do not break legacy built-in-only hosts;
            // the control owner refuses app-required startup without a capture.
            let capture: AppSurfaceCapture?
            do { try refreshApp?(); capture = try appAdapter?.capture() } catch { capture = nil }
            await beforeBootHandoff?()
            guard !isTerminating, generation == expected else { return }
            let installed = try await executor.start(localReset: localReset, generation: expected, appMailbox: mailbox, appCapture: capture, browserMailbox: browser, requireFreshTaskStream: scheduledBrowserTask != nil)
            await afterBootHandoff?()
            guard !isTerminating, generation == expected else { return }
            coglets = installed
            let source = await executor.appSource(generation: expected)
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
                try await executor.finishAppStartup(generation: expected)
                guard !isTerminating, generation == expected else { return }
            } else { appMailbox = nil }
            state = .running; errorMessage = nil; faultHalted = false
            if automaticallyPolls {
                polling = Task { [weak self] in
                    while !Task.isCancelled {
                        try? await Task.sleep(for: .milliseconds(100))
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
        do { try await executor.stop(); state = .stopped; coglets = coglets.map { .init(id: $0.id, version: $0.version, status: .stopped) } }
        catch { fail(error) }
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
        browserMailbox?.openTurn()
        beforeTranscriptHandoff?()
        do {
            try refreshAppSurface()
            let received = try await executor.transcript(text, generation: expected, outputEpoch: outputEpoch)
            if generation == expected { deliver(received) }
        } catch { if generation == expected { haltForFault(); detachAppSurface(); try? await executor.stop(); fail(error) } }
    }
    public func poll() async {
        guard !isTerminating, state == .running, !busy else { return }
        let expected = generation
        do {
            try refreshAppSurface()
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
    public func diagnosticsForTesting() async -> [String] { await executor.diagnosticsForTesting() }
    func blockExecutorForTesting(entered: DispatchSemaphore, release: DispatchSemaphore) async {
        await executor.blockForTesting(entered: entered, release: release)
    }
    /// SIGKILL the live `cogletd` child (a real process-fatal fault).
    @discardableResult public func killHelperForTesting() async -> pid_t? { await executor.killHelper() }
    public func helperPIDForTesting() async -> pid_t? { await executor.helperPID }
    #endif
}

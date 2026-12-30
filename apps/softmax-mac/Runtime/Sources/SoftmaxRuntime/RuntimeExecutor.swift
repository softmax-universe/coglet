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

/// Every helper handle and SDK object is confined to this background actor.
/// No helper I/O happens on MainActor or a real-time audio callback.
actor RuntimeExecutor {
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
    #if COGLET_RUNTIME_TEST_HOOKS
    var peerClockSampler: (@Sendable () throws -> RuntimePeerClockSample)?
    func setPeerClockSampler(_ sampler: (@Sendable () throws -> RuntimePeerClockSample)?) { peerClockSampler = sampler }
    #endif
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
                                 receiverConfigURL: URL?, bootstrap: RuntimeBrowserBootstrap, generation: UInt64) throws -> BrowserSurfaceMailbox {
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
            let launch = RuntimeBrowserLaunch(original: configURL, receiver: receiverConfigURL)
            let executable = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/" + launch.helper)
            guard fm.isExecutableFile(atPath: executable.path) else { throw HostFailure("Bundled installed browser host missing") }
            let process = try RuntimeInstalledBrowserProcess(selection: selection, bootstrap: bootstrap) { input, output, control, surface, admin in
                try custody.spawnBrowser {
                    try launch.spawn(executable: executable, root: root, lockFD: lockFD,
                        input: input, output: output, control: control, surface: surface,
                        admin: admin, onExit: onHelperExit)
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
                              cogletID: String, faceWork: FaceWorkProvisioning?, workRouter: WorkRouterConfig?) throws {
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
        // Every supervised startup explicitly reconciles expired retransmissions
        // before listeners or guest execution. This app holds host.lock and the
        // helper owns the WAL: retirement preserves receipts and unknown outcomes,
        // and does not reset the SDK ledger or grant any new authority.
        arguments += ["--reconcile-retained-dispatches"]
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
                             profile: provision.profile, cogletID: id, faceWork: provision.faceWork, workRouter: workRouter)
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
            try surface.selectCaptureMode(handsFree: false)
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
                    browserLifetime: BrowserTaskLifetime? = nil) throws -> (accepted: Bool, actions: [RuntimeAction]) {
        guard generation == expected else { return (false, []) }
        guard let session, let token else { throw HostFailure("Runtime not connected") }
        do {
            // Drain old guest output while reflex cancellation is still fenced.
            try pump()
            let resumed = sink.output.resume(ifCurrent: outputEpoch)
            #if COGLET_RUNTIME_TEST_HOOKS
            tracePump("transcript resume=\(resumed) requested=\(outputEpoch) actual=\(sink.output.epoch)")
            #endif
            guard resumed else { return (false, []) }
            let utterance = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
            func publish() throws -> Bool {
                guard try session.publishObservation(token, kind: "speech.start", payload: .record([("utterance", .text(utterance)), ("position_ms", .unsigned(0))])) else { throw HostFailure("Speech grant expired or revoked") }
                guard try session.publishObservation(token, kind: "speech.end", payload: .record([("utterance", .text(utterance)), ("revision", .unsigned(1)), ("text", .text(text)), ("position_ms", .unsigned(0))])) else { throw HostFailure("Speech grant expired or revoked") }
                return true
            }
            guard browserLifetime?.isInputCurrent != false else { return (false, []) }
            _ = try publish()
            // An admitted input may race terminal after it queued frames, but
            // this scheduled stream can NEVER acquire a successor lifetime.
            // Its mailbox immediately refuses all later browser effects.
            guard browserLifetime?.isInputCurrent != false else { return (false, []) }
            try pumpSettled(session)
            return (true, drainFaceActions())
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
    func selectCaptureMode(handsFree: Bool, generation expected: UInt64) throws -> Bool {
        guard generation == expected, installedBrowser == nil, let session, let owner else { return false }
        providerWork = [:]; queued = []
        try session.selectCaptureMode(handsFree: handsFree)
        token = try session.openNativeObservationSession(owner: owner, epoch: session.grantEpoch)
        try pump()
        return true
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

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
// Shared by the runtime supervisor and its private native MCP control channel.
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
    let output: RuntimeFaceOutput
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
            if generation == expected, lifetime.isInputCurrent { deliver(received.actions) }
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
        let relay = HelperExitRelay(); exitRelay = relay
        let output = RuntimeFaceOutput { stop.stop(); relay.host?.recordFailures() }; self.output = output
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
    @discardableResult
    public func startInstalledBrowser(configURL: URL, browserDirectory: URL, receiverConfigURL: URL? = nil, bootstrap: RuntimeBrowserBootstrap,
                                      attach: @MainActor (BrowserSurfaceMailbox) throws -> Void) async
        -> RuntimeBrowserStartResult {
        guard !busy, !isTerminating, state != .running else { return .refused }
        busy = true; defer { busy = false }
        generation &+= 1; let expected = generation
        do {
            try custody.beginBrowserStart()
            installedBrowserMode = true
            let mailbox = try await executor.prepareInstalledBrowser(configURL: configURL, browserDirectory: browserDirectory,
                receiverConfigURL: receiverConfigURL, bootstrap: bootstrap, generation: expected)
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
            return .started
        } catch {
            detachAppSurface(); try? await executor.stop()
            if !isTerminating, generation == expected { fail(HostFailure("Installed browser startup refused")) }
            // Reported even if the child's exit notice advanced the generation first.
            return error is RuntimeBrowserCredentialRejected ? .credentialRejected : .refused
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
            let installed = try await executor.start(localReset: localReset, generation: expected, handsFree: handsFreeCaptureMode,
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
    public var canSubmitTranscript: Bool { !isTerminating && state == .running && !busy && browserMailbox?.schedulerBound != true }
    @discardableResult
    public func submitTranscript(_ text: String, generation expected: UInt64) async -> Bool {
        guard !isTerminating, state == .running, !busy, generation == expected else { return false }
        let outputEpoch = output.epoch
        if browserMailbox?.schedulerBound == true {
            // Supersede/clean the scheduled attempt, but never let delayed
            // output from its provisioned stream borrow a local turn's token.
            browserMailbox?.openTurn()
            return false
        }
        // An installed stream is bound to ONE original lifetime. Replacing the
        // mailbox turn would kill it before its first ordinary observation.
        if !installedBrowserMode { browserMailbox?.openTurn() }
        beforeTranscriptHandoff?()
        do {
            try refreshAppSurface()
            await refreshExtensionSurfaces()
            guard !isTerminating, state == .running, !busy, generation == expected else { return false }
            let received = try await executor.transcript(text, generation: expected, outputEpoch: outputEpoch)
            guard !isTerminating, state == .running, generation == expected else { return false }
            deliver(received.actions)
            return received.accepted
        } catch {
            if generation == expected { haltForFault(); detachAppSurface(); try? await executor.stop(); fail(error) }
            return false
        }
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
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
    /// Stops/drains the old SDK session and its work before replacement caps/grants.
    /// Selection is local-only and deliberately never persisted as an automatic mic start.
    public func selectCaptureMode(_ mode: SurfaceCaptureMode) async -> Bool {
        // Record even a refused switch (for example mute during boot). The next
        // explicit start must not inherit the previous hands-free marker.
        let canReplace = !busy && !isTerminating && !installedBrowserMode && state == .running
        let selectedGeneration = generation
        await executor.selectCaptureMode(mode)
        guard canReplace, !busy, !isTerminating, state == .running,
              generation == selectedGeneration else { return false }
        let expected = generation &+ 1
        await stop()
        // A selection is not recovery authority. Never clear a fault, or race a
        // concurrent lifecycle change, by automatically starting another helper.
        guard !busy, !isTerminating, state == .stopped, generation == expected else { return false }
        await start()
        return state == .running
=======
    private var handsFreeCaptureMode = false
    /// An orderly replacement rebuilds sibling app/extension custody too. Never
    /// relabel a live mailbox with the new speech grant epoch.
    public func selectCaptureMode(handsFree: Bool, generation expected: UInt64) async -> Bool {
        guard generation == expected, state == .running, !busy, !isTerminating, !installedBrowserMode else { return false }
        await stop()
        guard !isTerminating, state == .stopped else { return false }
        handsFreeCaptureMode = handsFree
        await boot(localReset: false)
        return !isTerminating && state == .running && handsFreeCaptureMode == handsFree
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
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
    func deliver(_ received: [RuntimeAction]) {
        guard !isTerminating else { return }
        for var action in received where output.isLive(action) {
            let late = DispatchTime.now().uptimeNanoseconds / 1000 >= action.deadline
            action.observedAt = Date()
            actions.append(action); if actions.count > 128 { actions.removeFirst() }
            // A late action is listed with its code and never reaches the renderer.
            if late { complete(action, error: "deadline_exceeded") }
            else if let onAction { onAction(action) }
            else { complete(action, error: "unavailable") }
        }
    }
    /// Called only by the native renderer, never on synthesis completion alone.
    public func complete(_ action: RuntimeAction, error: String? = nil) {
        output.complete(action, error: error)
        recordFailures()
    }
    /// Lists the code of the receipt that the SDK gets: the first one wins.
    private func recordFailures() {
        for failure in output.takeFailures() {
            guard let index = actions.lastIndex(where: { $0.ticket == failure.ticket }) else { continue }
            actions[index].errorCode = failure.code
        }
    }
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
    func captureModeForTesting() async -> SurfaceCaptureMode { await executor.captureModeForTesting() }
    #endif
}

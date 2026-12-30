import AppKit
import AVFoundation
import CoreGraphics
import Network
import OSLog
import Speech
import SoftmaxCore
import FaceMac

@MainActor private final class AppRealtimeTokens: RealtimeTokenSource {
    weak var shell: ShellModel?
    init(shell: ShellModel) { self.shell = shell }
    func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken {
        guard let connection = shell?.hubConnection else { throw HubError.unavailable }
        return try await connection.mintRealtimeToken(route: route)
    }
}

/// Connects the existing PTT capture and FaceAudioKit render owners. Warming
/// sockets cannot open capture. All background callbacks are generation fenced.
@MainActor final class AppRealtimeVoice: WarmEarsMicrophone {
    private static let log = Logger(subsystem: "com.softmax.app", category: "voice")
    weak var shell: ShellModel?
    /// The router turn the current timings belong to.
    private var timedTurn: String?
    let session: RealtimeVoiceSession
    let stopHandsFreeCapture: () -> Void
    private(set) var browserWork: BrowserWorkSettingsOwner!
    private var timer: Timer?
    private var sleepObserver: NSObjectProtocol?
    private var wakeObserver: NSObjectProtocol?
    private var pathMonitor: NWPathMonitor?
    private var previous: AppState = .idle
    private var localTask: Task<Void, Never>?
    private var transcriptHold: Task<Void, Never>?
    private var enabled = true
    private var sleeping = false
    /// This provider reply is being shown, not played.
    private var silentReply = false
    private var replyTurn: String?
    private let transcribe: @MainActor (Utterance) async throws -> String
    private let deliver: @MainActor (String) async throws -> Void
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
    var captureSwitch: Task<Void, Never>?
    var captureSelection = UUID()
    var handsInput = HandsFreeInput()
    var handsOperation: UInt64 = 0
    var handsTurnOpen = false
    var isOpen: Bool {
        (shell?.handsFree == true ? SpeechCaptureMode.handsFree : .pushToTalk)
            .isOpen(pttListening: shell?.ptt.state == .listening, handsFreeRunning: shell?.handsFreeLive == true)
    }
    lazy var warm = WarmEarsController(microphone: self, now: { ProcessInfo.processInfo.systemUptime },
=======
    private var modeTask: Task<Void, Never>?
    private var modeRevision: UInt64 = 0
    private var handsFreeCapture: HandsFreeCapture?
    var isOpen: Bool { handsFreeCapture?.isOpen == true || shell?.ptt.state == .listening }
    private lazy var warm = WarmEarsController(microphone: self, now: { ProcessInfo.processInfo.systemUptime },
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
        canReconnect: { [weak self] in
            guard let self else { return false }
            return canPrewarmCloudVoice && !session.isTurnActive
        },
        connect: { [weak self] in self?.session.warm() }, disconnect: { [weak self] _ in self?.session.close() })
    init(shell: ShellModel, transcribe: (@MainActor (Utterance) async throws -> String)? = nil,
         deliver: (@MainActor (String) async throws -> Void)? = nil,
         session injectedSession: RealtimeVoiceSession? = nil, stopHandsFreeCapture: (() -> Void)? = nil) {
        self.shell = shell
        self.stopHandsFreeCapture = stopHandsFreeCapture ?? { [weak shell] in shell?.captureModePlayback.duplex.stopCapture() }
        self.deliver = deliver ?? { [weak shell] text in
            guard let shell else { throw CancellationError() }
            try await shell.deliverConversation(text, source: .voice, generation: shell.runtime.generation)
        }
        self.transcribe = transcribe ?? { [weak shell] utterance in
            guard let shell else { throw CancellationError() }
            return try await shell.recognizer.transcribe(utterance)
        }
        let manager = RealtimeSessionManager(preferred: shell.preferredVoiceRoute, tokens: AppRealtimeTokens(shell: shell))
        manager.localSpeechAvailable = LocalSpeechInput.recognizer()?.supportsOnDeviceRecognition == true
        session = injectedSession ?? RealtimeVoiceSession(manager: manager)
        session.requiresSessionAdmission = true
        session.transcriptionOnly = false
        browserWork = BrowserWorkSettingsOwner(shell: shell, session: session)
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
        session.onRoute = { [weak self, weak shell] route, reason in
            if shell?.handsFreeLive == true, route != .openaiRealtime && route != .geminiLive {
                self?.stopHandsFree()
                shell?.handsFree = false
            }
            if route != .openaiRealtime && route != .geminiLive { shell?.handsFree = false }
=======
        session.onRoute = { [weak shell] route, reason in
            if route == .localMac || route == .text { shell?.stopHandsFree() }
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
            shell?.activeVoiceRoute = route; shell?.voiceRouteReason = reason
        }
        session.onReady = { [weak self] in self?.warm.connected() }
        session.onWarmFailed = { [weak self] in self?.warm.warmFailed() }
        // Monotonic actual milestones; the line holds only names and ms offsets. Read them back with
        // `log show --predicate 'subsystem == "com.softmax.app" && category == "voice"'`.
        session.onTiming = { line in Self.log.notice("turn \(line, privacy: .public)") }
        shell.ptt.onNativeMute = { [weak shell] in
            guard let shell, shell.handsFree || shell.handsFreeMicLive || shell.handsFreeTransitioning else { return false }
            shell.stopHandsFree(); return true
        }
        shell.ptt.onMilestone = { [weak self] milestone in
            if milestone == .keyDown { self?.timedTurn = nil }
            self?.session.mark(milestone)
        }
        shell.faceHost.hubConversation.onMilestone = { [weak self] turn, milestone in
            guard let self, turn == timedTurn else { return }
            session.mark(milestone)
        }
        shell.ptt.consumeKeyPress = { [weak shell] in
            guard let shell, shell.handsFree else { return false }
            shell.handsFree = false
            return true
        }
        // Live upload rides the existing PTT/FaceAudioKit capture; no second engine.
        shell.ptt.onLiveFrame = { [weak self, weak shell] frame, operation in
            shell?.recognizer.append(frame)
            self?.session.liveFrame(frame, operation: operation)
        }
        session.onAudio = { [weak self, weak shell] frames in
            guard let self, let shell else { return }
            if !shell.faceHost.speech.active, !shell.replies.modes.speaks { silentReply = true }
            guard !silentReply else { return }
            if !shell.faceHost.speech.active { session.playbackBegan() }
            try shell.faceHost.enqueueRealtime(frames)
        }
        session.onAudioEnd = { [weak self, weak shell] in
            // Unplayed audio has no playback callback to close the provider's output item.
            if let self, silentReply { silentReply = false; session.playbackEnded(cancelled: false) }
            shell?.faceHost.finishRealtime()
        }
        session.onStopAudio = { [weak self, weak shell] in self?.silentReply = false; shell?.faceHost.stopRealtime() }
        session.onReplyText = { [weak self, weak shell] text, operation in
            guard let self else { return }
            // Capture operations restart at one for every Hands-Free lifetime and
            // overlap PTT's counter. Mode changes close/fence the session, so its
            // incarnation keeps a still-visible predecessor reply distinct.
            let turn = "realtime-\(session.incarnation.uuidString)-\(operation)"
            replyTurn = turn
            shell?.replies.presenter.append(text, turn: turn)
        }
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
        session.onSocketClosed = { [weak self] in
            self?.shell?.handsFree = false
            self?.warm.socketClosed()
        }
=======
        session.onSocketClosed = { [weak self] in self?.shell?.stopHandsFree(); self?.warm.socketClosed() }
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
        session.onPartialTranscript = { [weak shell] text, operation in
            guard let shell else { return }
            if shell.handsFree { return }
            guard shell.ptt.state == .listening, shell.ptt.operationID == operation else { return }
            shell.liveTranscript.update(text, operation: operation, fromProvider: true)
        }
        session.onTranscript = { [weak self] text, operation in self?.transcribed(text, operation: operation) }
        shell.ptt.onCancel = { [weak self, weak shell] in
            guard let self else { return }
            if self.handsFreeCapture?.isOpen == true { shell?.stopHandsFree() }
            localTask?.cancel(); localTask = nil; shell?.recognizer.cancel()
            transcriptHold?.cancel(); shell?.liveTranscript.clear()
            session.cancelTurn()
            finishWarmTurn()
        }
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
        session.onTurnFinished = { [weak self, weak shell] in
            if shell?.handsFree == true {
                if let turn = self?.replyTurn { shell?.replies.presenter.finish(turn) }
                return
            }
            self?.finishWarmTurn()
            if let turn = self?.replyTurn { shell?.replies.presenter.finish(turn) }
            if let shell, !shell.faceHost.speech.active { shell.finishSpeechInput(operation: shell.ptt.operationID) }
=======
        session.onTurnFinished = { [weak self] in
            guard let self else { return }
            finishProviderTurn(continuousCaptureOpen: handsFreeCapture?.isOpen == true)
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
        }
        session.onTurnLost = { [weak shell] in shell?.recordVoiceTurnFailed(VoiceNotices.provider) }
        session.onFallback = { [weak self] utterance in self?.local(utterance) }
        shell.faceHost.observedPlayback.onRendered = { [weak self] frames in self?.session.renderedFrames(frames) }
        // Runtime event forwarding is installed separately; it never invokes an
        // app executor directly or infers an execution grant from a tool name.
        session.onEvent = { [weak self, weak shell] event in
            if let owner = self?.browserWork, owner.selected { owner.observe(event) }
            else { shell?.deliverRealtimeEvent(event) }
        }
        session.onSessionClosed = { [weak shell, weak session = session] id in
            guard let session else { return }
            shell?.deliverRealtimeSessionClosed(id, incarnation: session.incarnation)
        }
        session.onFence = { [weak self, weak shell] incarnation in
            if shell?.handsFreeLive == true { self?.stopHandsFree(); shell?.handsFree = false }
            shell?.faceHost.retireRealtime()
            shell?.fenceRealtimeGeneration(incarnation)
        }
        // Token expiry and the warm socket's idle limit; FaceHost follows playback.
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.enabled, self.shell != nil else { return }
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
                if self.shell?.handsFreeLive == true {
                    let permissions = self.shell?.ptt.permissionProvider?() ?? self.shell?.permissions
                    if permissions?.canUseGlobalPushToTalk != true || self.shell?.runtime.state != .running {
                        self.shell?.handsFree = false
                    }
=======
                if self.handsFreeCapture?.isOpen == true,
                   let shell = self.shell,
                   (AVCaptureDevice.authorizationStatus(for: .audio) != .authorized || !CGPreflightListenEventAccess()
                    || shell.runtime.state != .running || NSApp.isHidden) {
                    shell.stopHandsFree()
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
                }
                self.session.tick(); self.warm.tick()
            }
        }
        timer?.tolerance = 0.2
        sleepObserver = NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willSleepNotification,
            object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in
                    guard let self else { return }
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
                    self.sleeping = true; self.shell?.handsFree = false; self.shell?.ptt.cancel(); self.warm.systemWillSleep()
=======
                    self.shell?.stopHandsFree()
                    self.sleeping = true; self.shell?.ptt.cancel(); self.warm.systemWillSleep()
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
                }
            }
        wakeObserver = NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification,
            object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in self?.sleeping = false; self?.activity() }
            }
        let monitor = NWPathMonitor(); pathMonitor = monitor
        monitor.pathUpdateHandler = { [weak self] path in
            let report = VoiceNetworkPath(satisfied: path.status == .satisfied,
                interfaces: path.availableInterfaces.map { "\($0.index):\($0.name):\($0.type)" },
                gateways: path.gateways.map { String(describing: $0) })
            MainActor.assumeIsolated { self?.pathChanged(report) }
        }
        // Preserve report ordering with the turn and microphone state changes.
        monitor.start(queue: .main)
        syncConversationMode()
        activity()
    }
    /// A local user action only. Stop hardware first, then serialize epoch/caps
    /// replacement behind old observation delivery. Never restart on a stale task.
    func captureModeChanged() {
        guard let shell, enabled else { return }
        modeRevision &+= 1; let revision = modeRevision
        stopHandsFreeCapture()
        shell.ptt.cancel(); localTask?.cancel(); transcriptHold?.cancel()
        session.close(); warm.close()
        shell.faceHost.observedPlayback.selectDevice(shell.pttPlayback)
        let prior = modeTask, observations = shell.realtimeEventDelivery
        let requested = shell.handsFree
        shell.handsFreeTransitioning = true
        modeTask = Task { [weak self, weak shell] in
            await prior?.value; await observations?.value
            guard let self, let shell, revision == modeRevision, enabled else { return }
            defer { if revision == modeRevision { shell.handsFreeTransitioning = false } }
            let published = await shell.runtime.selectCaptureMode(handsFree: requested, generation: shell.runtime.generation)
            guard revision == modeRevision, enabled else { return }
            guard !requested || (published && !shell.testing && !sleeping
                && shell.permissions.microphone == .granted && shell.permissions.inputMonitoring == .granted
                && shell.hubConnection?.state == .connected
                && (shell.preferredVoiceRoute == .openaiRealtime || shell.preferredVoiceRoute == .geminiLive)
                && !browserWork.selected && !session.transcriptionOnly) else {
                shell.message = "Hands-Free is unavailable. Connect the router, start the speech runtime, and allow Microphone and Input Monitoring."
                shell.handsFree = false; return
            }
            guard requested else { activity(); return }
            let capture = HandsFreeCapture(makeAudio: shell.handsFreeAudio.makeCapture)
            handsFreeCapture = capture
            capture.onBegin = { [weak self, weak shell] operation in
                guard let self, let shell, self.handsFreeCapture?.isOpen == true else { return }
                localTask?.cancel(); shell.cancelHubConversation()
                session.replaceTurn(operation: operation)
            }
            capture.onFrame = { [weak self] frame, operation in self?.session.liveFrame(frame, operation: operation) }
            capture.onSubmit = { [weak self] utterance in self?.session.submit(utterance) }
            capture.onFailure = { [weak shell] in shell?.stopHandsFree() }
            capture.onChange = { [weak shell, weak capture] in
                guard let shell else { return }
                shell.handsFreeMicLive = capture?.isOpen == true
                shell.faceHost.updateFromShell(); shell.onTalkChange?()
            }
            shell.faceHost.observedPlayback.selectDevice(shell.handsFreeAudio)
            shell.onTalkWillStart?()
            warm.turnBegan()
            do { try capture.start() }
            catch { shell.recordVoiceTurnFailed(VoiceNotices.microphone); shell.handsFree = false }
        }
    }
    func stopHandsFreeCapture() {
        handsFreeCapture?.stop(); handsFreeCapture = nil
        shell?.handsFreeMicLive = false
    }
    /// Testable report seam; a working-path change never interrupts a live turn.
    func pathChanged(_ report: VoiceNetworkPath) {
        guard enabled else { return }
        if !report.satisfied { shell?.handsFree = false }
        session.manager.networkReachable = report.satisfied
        let retired = session.pathChanged(report, microphoneOpen: isOpen)
        if !report.satisfied { shell?.stopHandsFree(); shell?.ptt.cancel(); warm.networkLost() }
        else if retired { warm.close(); activity() }
    }
    private var canPrewarmCloudVoice: Bool {
        enabled && !sleeping && session.manager.networkReachable && !isOpen && (session.manager.preferred == .openaiRealtime || session.manager.preferred == .geminiLive)
            && shell?.hubConnection?.state == .connected
    }
    private func refreshPreferredRoute() {
        guard enabled else { return }
        switch session.manager.preferred {
        case .localMac, .text: session.warm()
        case .openaiRealtime, .geminiLive:
            if canPrewarmCloudVoice { warm.userActive() }
            else if shell?.hubConnection?.state != .connected {
                shell?.activeVoiceRoute = session.manager.localSpeechAvailable ? .localMac : .text
                shell?.voiceRouteReason = "hub_disconnected"
            }
        }
    }
    /// A paired router owns the conversation, so the provider only transcribes (no spoken
    /// reply, no session admission). Switching modes retires any socket of the other mode.
    func syncConversationMode() {
        let remote = RealtimeVoiceSession.usesTextTurns(
            remote: shell?.hubConnection?.conversationDestination == .remote,
            delegatesLiveVoiceToFace: shell?.hubConnection?.delegatesLiveVoiceToFace == true)
        let needsAdmission = !remote
        if session.transcriptionOnly != remote || session.requiresSessionAdmission != needsAdmission {
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
            shell?.handsFree = false
            shell?.ptt.cancel(); session.close(); warm.close()
=======
            shell?.stopHandsFree(); shell?.ptt.cancel(); session.close(); warm.close()
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
            session.transcriptionOnly = remote
            session.requiresSessionAdmission = needsAdmission
        }
        refreshPreferredRoute()
    }
    /// Reply presentation ends per turn; only microphone/session cleanup waits
    /// for the end of a continuous capture lifetime.
    func finishProviderTurn(continuousCaptureOpen: Bool) {
        if let turn = replyTurn { shell?.replies.presenter.finish(turn) }
        guard !continuousCaptureOpen else { return }
        finishWarmTurn()
        if let shell, !shell.faceHost.speech.active { shell.finishSpeechInput(operation: shell.ptt.operationID) }
    }
    private func finishWarmTurn() {
        guard shell?.handsFree != true else { return }
        guard warm.state == .inUse, shell?.ptt.state != .listening,
              !(session.transcriptionOnly && session.isTurnActive) else { return }
        if session.isReady { warm.turnEnded() } else { warm.close() }
    }
    /// A turn is still current while its PTT operation is unchanged. Delivery may
    /// start the reply, and `setState(.speaking)` advances the operation exactly
    /// once; that is this turn's own playback, not a replacement turn.
    private func isCurrent(_ operation: UInt64, in shell: ShellModel) -> Bool {
        shell.ptt.operationID == operation
            || (shell.ptt.state == .speaking && shell.ptt.operationID == operation &+ 1)
    }
    /// `finishSpeechInput` advances the operation, so warm-turn cleanup must be
    /// paired with it while the turn is known to be current.
    private func finishTurn(_ operation: UInt64, in shell: ShellModel) {
        shell.finishSpeechInput(operation: operation)
        finishWarmTurn()
    }
    private func transcribed(_ text: String, operation: UInt64) {
        localTask?.cancel()
        localTask = Task { @MainActor [weak self, weak shell] in
            guard !Task.isCancelled, let self, let shell, shell.ptt.operationID == operation,
                  shell.ptt.state == .thinking else { return }
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty {
                shell.replies.presenter.notice(VoiceNotices.silence)
                shell.finishSpeechInput(operation: operation)
                self.finishWarmTurn()
                return
            }
            do {
                try await self.deliver(trimmed)
                guard !Task.isCancelled, self.isCurrent(operation, in: shell) else { return }
                shell.recordVoiceTurnDelivered()
                self.finishTurn(operation, in: shell)
            } catch {
                guard !Task.isCancelled, self.isCurrent(operation, in: shell) else { return }
                if shell.hubConnection?.conversationDestination == .remote {
                    shell.voiceRouteReason = "router_conversation_unavailable"
                    shell.recordVoiceTurnFailed(VoiceNotices.router)
                } else {
                    shell.recordVoiceTurnFailed(VoiceNotices.runtime)
                }
                self.finishTurn(operation, in: shell)
            }
        }
    }
    func activity() { guard enabled else { return }; if canPrewarmCloudVoice { warm.userActive() } }
    func stateChanged() {
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
        guard let shell, enabled else { return }
        if shell.handsFree { return }
=======
        guard let shell, enabled, !shell.handsFree else { return }
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
        let state = shell.ptt.state
        defer { previous = state }
        if state == .listening && previous != .listening {
            localTask?.cancel(); shell.recognizer.cancel()
            transcriptHold?.cancel()
            let operation = shell.ptt.operationID
            shell.liveTranscript.begin(operation)
            if shell.preferredVoiceRoute != .text, !shell.testing {
                shell.recognizer.startStreaming { [weak shell] text in
                    guard let shell, shell.ptt.state == .listening, shell.ptt.operationID == operation else { return }
                    shell.liveTranscript.update(text, operation: operation)
                }
            }
            warm.turnBegan(); session.begin(operation: operation)
        }
        if previous == .listening && state == .thinking {
            shell.recognizer.finishStreaming()
            shell.liveTranscript.release()
            transcriptHold = Task { [weak shell] in
                do { try await Task.sleep(for: .milliseconds(700)) } catch { return }
                shell?.liveTranscript.clear()
            }
        } else if state != previous && state != .listening
                    && (previous == .listening || state == .speaking || state == .error) {
            // A turn that merely ends keeps the brief hold, until a reply takes its place.
            transcriptHold?.cancel(); shell.liveTranscript.clear(); shell.recognizer.finishStreaming()
        }
        if previous == .listening && (state == .idle || state == .error) {
            session.cancelTurn()
            finishWarmTurn()
        }
    }
    func routerTurnSent(_ turn: String) { timedTurn = turn; session.mark(.sent) }
    /// Times a local voice command's app launch, only while its PTT operation is still current.
    func localLaunchObserver() -> (@MainActor @Sendable () -> Void)? {
        guard let operation = shell?.ptt.operationID else { return nil }
        return { [weak self] in
            guard let self, shell?.ptt.operationID == operation else { return }
            session.mark(.nativeLaunchDispatch)
        }
    }
    /// Times a tool call's app launch, only while the router turn that answers the current voice turn
    /// is live. The router names no turn on these calls, so the app's own live turn decides.
    func routerLaunchObserver() -> (@MainActor @Sendable () -> Void)? {
        guard let turn = timedTurn, shell?.faceHost.hubConversation.turn == turn else { return nil }
        return { [weak self] in
            guard let self, timedTurn == turn, shell?.faceHost.hubConversation.turn == turn else { return }
            session.mark(.nativeLaunchDispatch)
        }
    }
    func submit(_ utterance: Utterance) { session.submit(utterance) }
    func interrupt() {
        if shell?.handsFreeLive == true { session.interrupt(); return }
        localTask?.cancel(); shell?.recognizer.cancel()
        if session.transcriptionOnly { session.cancelTurn(); finishWarmTurn() }
        else if session.isTurnActive { session.interrupt() }
    }
    /// The hub's token broker is only usable once connected; the launch-time
    /// pre-warm races its handshake, so warm again as soon as it connects.
    func hubConnected() {
        guard enabled, session.manager.preferred == .openaiRealtime || session.manager.preferred == .geminiLive else { return }
        refreshPreferredRoute()
    }
    func hubDisconnected() {
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
        shell?.handsFree = false
=======
        shell?.stopHandsFree()
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
        guard session.manager.preferred == .openaiRealtime || session.manager.preferred == .geminiLive else { return }
        shell?.ptt.cancel(); session.close(); warm.networkLost()
        shell?.activeVoiceRoute = session.manager.localSpeechAvailable ? .localMac : .text
        shell?.voiceRouteReason = "hub_disconnected"
    }
    func routeChanged() {
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
        shell?.handsFree = false
=======
        shell?.stopHandsFree()
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
        shell?.ptt.cancel(); session.close(); warm.close()
        if let shell { session.manager.preferred = shell.preferredVoiceRoute }
        refreshPreferredRoute()
    }
    func close() {
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
        captureSelection = UUID(); captureSwitch?.cancel(); stopHandsFree()
        enabled = false; localTask?.cancel(); shell?.recognizer.cancel()
=======
        enabled = false; stopHandsFreeCapture(); modeTask?.cancel(); shell?.handsFree = false
        localTask?.cancel(); shell?.recognizer.cancel()
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
        transcriptHold?.cancel(); shell?.liveTranscript.clear()
        shell?.ptt.onNativeMute = nil; shell?.ptt.onMilestone = nil; shell?.ptt.onLiveFrame = nil; shell?.ptt.onCancel = nil
        shell?.faceHost.hubConversation.onMilestone = nil
        warm.close(); session.close(); timer?.invalidate(); timer = nil
        pathMonitor?.cancel(); pathMonitor = nil
        if let sleepObserver { NSWorkspace.shared.notificationCenter.removeObserver(sleepObserver) }
        if let wakeObserver { NSWorkspace.shared.notificationCenter.removeObserver(wakeObserver) }
        sleepObserver = nil; wakeObserver = nil
    }
    private func local(_ utterance: Utterance) {
        localTask?.cancel()
        localTask = Task { [weak self, weak shell] in
            guard let self, let shell, shell.ptt.operationID == utterance.operationID else { return }
            let generation = shell.runtime.generation
            do {
                guard session.route != .text else {
                    shell.activeVoiceRoute = .text
                    shell.voiceRouteReason = shell.preferredVoiceRoute == .text ? nil : "local_speech_unavailable"
                    shell.recordVoiceTurnFailed(shell.preferredVoiceRoute == .text ? VoiceNotices.textOnly : VoiceNotices.unavailable)
                    finishTurn(utterance.operationID, in: shell)
                    return
                }
                let text: String
                do {
                    text = try await transcribe(utterance)
                } catch {
                    guard !Task.isCancelled, shell.ptt.operationID == utterance.operationID else { return }
                    // Recognition is local even when its transcript is destined for a router.
                    // Do not diagnose a delivery failure before delivery has been attempted.
                    shell.activeVoiceRoute = .text
                    shell.voiceRouteReason = "local_speech_unavailable"
                    shell.recordVoiceTurnFailed(error as? LocalSpeechInput.Failure == .permissionDenied
                        ? VoiceNotices.speechPermission : VoiceNotices.speech)
                    finishTurn(utterance.operationID, in: shell)
                    return
                }
                guard !Task.isCancelled, shell.ptt.operationID == utterance.operationID, shell.ptt.state == .thinking else { return }
                session.mark(.transcript)
                if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    shell.replies.presenter.notice(VoiceNotices.silence)
                    finishTurn(utterance.operationID, in: shell)
                    return
                }
                try await shell.deliverConversation(text, source: .voice, generation: generation)
                guard !Task.isCancelled, isCurrent(utterance.operationID, in: shell) else { return }
                shell.recordVoiceTurnDelivered()
                finishTurn(utterance.operationID, in: shell)
            } catch {
                guard !Task.isCancelled, isCurrent(utterance.operationID, in: shell) else { return }
                if shell.hubConnection?.conversationDestination == .remote {
                    shell.voiceRouteReason = "router_conversation_unavailable"
                    shell.recordVoiceTurnFailed(VoiceNotices.router)
                } else {
                    shell.recordVoiceTurnFailed(VoiceNotices.runtime)
                }
                finishTurn(utterance.operationID, in: shell)
            }
        }
    }
}

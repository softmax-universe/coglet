import AppKit
import Network
import Speech
import SoftmaxCore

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
    private weak var shell: ShellModel?
    let session: RealtimeVoiceSession
    private(set) var browserWork: BrowserWorkSettingsOwner!
    private var timer: Timer?
    private var sleepObserver: NSObjectProtocol?
    private var wakeObserver: NSObjectProtocol?
    private var pathMonitor: NWPathMonitor?
    private var previous: AppState = .idle
    private var localTask: Task<Void, Never>?
    private var enabled = true
    private let transcribe: @MainActor (Utterance) async throws -> String
    var isOpen: Bool { shell?.ptt.state == .listening }
    private lazy var warm = WarmEarsController(microphone: self, now: { ProcessInfo.processInfo.systemUptime },
        connect: { [weak self] in self?.session.warm() }, disconnect: { [weak self] _ in self?.session.close() })
    init(shell: ShellModel, transcribe: (@MainActor (Utterance) async throws -> String)? = nil) {
        self.shell = shell
        self.transcribe = transcribe ?? { [weak shell] utterance in
            guard let shell else { throw CancellationError() }
            return try await shell.recognizer.transcribe(utterance)
        }
        let manager = RealtimeSessionManager(preferred: shell.preferredVoiceRoute, tokens: AppRealtimeTokens(shell: shell))
        manager.localSpeechAvailable = SFSpeechRecognizer()?.supportsOnDeviceRecognition == true
        session = RealtimeVoiceSession(manager: manager)
        session.requiresSessionAdmission = true
        browserWork = BrowserWorkSettingsOwner(shell: shell, session: session)
        session.onRoute = { [weak shell] route, reason in
            shell?.activeVoiceRoute = route; shell?.voiceRouteReason = reason
        }
        session.onReady = { [weak self] in self?.warm.connected() }
        session.onWarmFailed = { [weak self] in self?.warm.warmFailed() }
        // Monotonic actual milestones; the line holds only names and ms offsets.
        session.onTiming = { [weak shell] line in shell?.voiceTimingDiagnostics = line }
        shell.ptt.onMilestone = { [weak self] milestone in self?.session.mark(milestone) }
        // Live upload rides the existing PTT/FaceAudioKit capture; no second engine.
        shell.ptt.onLiveFrame = { [weak self] frame, operation in self?.session.liveFrame(frame, operation: operation) }
        session.onAudio = { [weak self, weak shell] frames in
            guard let self, let shell else { return }
            if !shell.faceHost.speech.active { session.playbackBegan() }
            try shell.faceHost.enqueueRealtime(frames)
        }
        session.onAudioEnd = { [weak shell] in shell?.faceHost.finishRealtime() }
        session.onStopAudio = { [weak shell] in shell?.faceHost.stopRealtime() }
        session.onTurnFinished = { [weak self, weak shell] in
            self?.warm.turnEnded()
            if let shell, !shell.faceHost.speech.active { shell.finishSpeechInput(operation: shell.ptt.operationID) }
        }
        session.onFallback = { [weak self] utterance in self?.local(utterance) }
        shell.faceHost.observedPlayback.onRendered = { [weak self] frames in self?.session.renderedFrames(frames) }
        // Runtime event forwarding is installed separately; it never invokes an
        // app executor directly or infers an execution grant from a tool name.
        session.onEvent = { [weak self, weak shell] event in
            if let owner = self?.browserWork, owner.selected { owner.observe(event) }
            else { shell?.deliverRealtimeEvent(event) }
        }
        session.onFence = { [weak shell] incarnation in shell?.fenceRealtimeGeneration(incarnation) }
        timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
            Task { @MainActor in
                guard let self, self.enabled, let shell = self.shell else { return }
                shell.faceHost.observedPlayback.sample(); shell.faceHost.speech.tick()
                self.session.tick(); self.warm.tick()
            }
        }
        sleepObserver = NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.willSleepNotification,
            object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in
                    guard let self else { return }; self.shell?.ptt.cancel(); self.warm.systemWillSleep()
                }
            }
        wakeObserver = NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification,
            object: nil, queue: .main) { [weak self] _ in Task { @MainActor in self?.activity() } }
        let monitor = NWPathMonitor(); pathMonitor = monitor
        monitor.pathUpdateHandler = { [weak self] path in
            let reachable = path.status == .satisfied
            Task { @MainActor in
                guard let self, self.enabled else { return }
                self.session.manager.networkReachable = reachable
                if !reachable { self.shell?.ptt.cancel(); self.warm.networkLost() }
            }
        }
        monitor.start(queue: DispatchQueue(label: "softmax.voice.network"))
        activity()
    }
    func activity() { guard enabled else { return }; warm.userActive() }
    func stateChanged() {
        guard let shell, enabled else { return }
        let state = shell.ptt.state
        defer { previous = state }
        if state == .listening && previous != .listening {
            localTask?.cancel(); shell.recognizer.cancel()
            warm.turnBegan(); session.begin(operation: shell.ptt.operationID)
        }
        if previous == .listening && (state == .idle || state == .error) { session.close(); warm.turnEnded() }
    }
    func submit(_ utterance: Utterance) { session.submit(utterance) }
    func interrupt() {
        localTask?.cancel(); shell?.recognizer.cancel()
        if session.isTurnActive { session.interrupt() }
    }
    /// The hub's token broker is only usable once connected; the launch-time
    /// pre-warm races its handshake, so warm again as soon as it connects.
    func hubConnected() {
        guard enabled, session.manager.preferred == .openaiRealtime || session.manager.preferred == .geminiLive else { return }
        warm.userActive()
    }
    func hubDisconnected() {
        guard session.manager.preferred == .openaiRealtime || session.manager.preferred == .geminiLive else { return }
        shell?.ptt.cancel(); session.close(); warm.networkLost()
        shell?.activeVoiceRoute = session.manager.localSpeechAvailable ? .localMac : .text
        shell?.voiceRouteReason = "hub_disconnected"
    }
    func routeChanged() {
        shell?.ptt.cancel(); session.close(); warm.close()
        if let shell { session.manager.preferred = shell.preferredVoiceRoute }
        activity()
    }
    func close() {
        enabled = false; localTask?.cancel(); shell?.recognizer.cancel()
        shell?.ptt.onMilestone = nil; shell?.ptt.onLiveFrame = nil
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
                guard session.route != .text else { throw HubError.unavailable }
                let text: String
                do {
                    text = try await transcribe(utterance)
                } catch {
                    guard !Task.isCancelled, shell.ptt.operationID == utterance.operationID else { return }
                    // Recognition is local even when its transcript is destined for a router.
                    // Do not diagnose a delivery failure before delivery has been attempted.
                    shell.activeVoiceRoute = .text
                    shell.voiceRouteReason = "local_speech_unavailable"
                    shell.recordVoiceTurnFailed("Speech unavailable. Use typed input; no audio was uploaded by the local fallback.")
                    shell.finishSpeechInput(operation: utterance.operationID)
                    warm.turnEnded()
                    return
                }
                guard !Task.isCancelled, shell.ptt.operationID == utterance.operationID, shell.ptt.state == .thinking else { return }
                try await shell.deliverConversation(text, source: .voice, generation: generation)
                shell.recordVoiceTurnDelivered()
                shell.finishSpeechInput(operation: utterance.operationID)
            } catch {
                guard !Task.isCancelled, shell.ptt.operationID == utterance.operationID else { return }
                if shell.hubConnection?.conversationDestination == .remote {
                    shell.voiceRouteReason = "router_conversation_unavailable"
                    shell.recordVoiceTurnFailed("Could not deliver this turn to the paired router. Check its connection and conversation support.")
                } else {
                    shell.activeVoiceRoute = .text
                    shell.voiceRouteReason = "local_speech_unavailable"
                    shell.recordVoiceTurnFailed("Speech unavailable. Use typed input; no audio was uploaded by the local fallback.")
                }
                shell.finishSpeechInput(operation: utterance.operationID)
            }
            warm.turnEnded()
        }
    }
}

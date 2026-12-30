import Foundation
import FaceMac

public enum PushToTalkKeyEvent: Sendable {
    case press, release, cancelled, permissionDenied
    /// Another key went down while a modifier talk key was held: it was typing, not talking.
    case otherKey
}
@MainActor public protocol PushToTalkKeySource: AnyObject {
    var onEvent: ((PushToTalkKeyEvent) -> Void)? { get set }
    var eventTimestamp: TimeInterval? { get }
    /// A possible hide gesture must not stream provisional audio to a provider.
    var allowsLiveFrames: Bool { get }
    func start() -> Bool
    func stop()
}
public extension PushToTalkKeySource {
    var eventTimestamp: TimeInterval? { nil }
    var allowsLiveFrames: Bool { true }
}
public enum TalkMode: String, Sendable { case hold, toggle }
public enum SpeechInput: Sendable, Equatable {
    case utterance(Utterance)
    case bargeIn(timestamp: TimeInterval)
}
public struct Utterance: Sendable, Equatable {
    public let operationID: UInt64
    public let frames: [PCMFrame]
    public let startedAt: TimeInterval
    public let endedAt: TimeInterval
    public init(operationID: UInt64, frames: [PCMFrame], startedAt: TimeInterval, endedAt: TimeInterval) {
        self.operationID = operationID; self.frames = frames; self.startedAt = startedAt; self.endedAt = endedAt
    }
}

/// Hardware-independent, main-actor serialized controller. All times are monotonic.
@MainActor public final class PushToTalk {
    public let speechInput: AsyncStream<SpeechInput>
    private let output: AsyncStream<SpeechInput>.Continuation
    private let keys: any PushToTalkKeySource
    private let audio: any AudioCapture
    private let now: () -> TimeInterval
    public var mode: TalkMode = .hold { didSet { cancel() } }
    public var permissions = PermissionSnapshot(microphone: .unknown, inputMonitoring: .unknown) {
        didSet {
            // UI capture bypasses only Input Monitoring, never microphone permission.
            if permissions.microphone != .granted || (!uiCaptureActive && !permissions.canUseGlobalPushToTalk) {
                cancel()
            }
        }
    }
    public private(set) var state: AppState = .idle
    /// Another face has the person (face arbitration): nothing starts a capture here.
    public var suppressed = false { didSet { if suppressed && state == .listening { cancel() } } }
    public private(set) var operationID: UInt64 = 0
    public private(set) var elapsed: TimeInterval = 0
    public var inputLevel: Float { state == .listening ? audio.inputLevel : 0 }
    /// Native hands-free owner can reserve the talk key as an immediate mute.
    public var onChange: (() -> Void)?
    /// A user/system cancel of an active listening/thinking/speaking turn (never fired by setState transitions).
    /// Local hands-free owner consumes the existing talk shortcut as instant mute.
    public var consumeKeyPress: (() -> Bool)?
    public var onCancel: (() -> Void)?
    public var routeToPermissions: (() -> Void)?
    public var permissionProvider: (() -> PermissionSnapshot)?
    public var stopPlayback: (() -> Void)?
    public var playStartSound: (() -> Void)?
    /// Fired synchronously on key-down, before the (possibly slow) capture
    /// start, so the UI can show the listening surface without waiting on audio.
    public var willStartCapture: (() -> Void)?
    /// Monotonic latency milestones (key_down/capture_start/key_up) for diagnostics.
    public var onMilestone: ((TurnTimingRecorder.Milestone) -> Void)?
    /// Live frames from the one existing capture owner, only while this press is
    /// held. Never an independent microphone: the stream is the AudioCapture's.
    public var onLiveFrame: ((PCMFrame, UInt64) -> Void)?
    private var liveTask: Task<Void, Never>?
    private var captureOpenedAt: TimeInterval = 0
    private var startedAt: TimeInterval?
    private var keyDown = false
    /// True while the capture that the held key press started is still running.
    private var pressOwnsCapture = false
    /// True while a capture was started from on-screen UI (no Input Monitoring needed).
    private var uiCaptureActive = false
    private var enabled = false
    private var timer: Task<Void, Never>?

    public init(keys: any PushToTalkKeySource, audio: any AudioCapture,
                now: @escaping () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }) {
        self.keys = keys; self.audio = audio; self.now = now
        (speechInput, output) = AsyncStream.makeStream(bufferingPolicy: .bufferingNewest(4))
    }
    /// `routingIfRefused: false` is for a start nobody asked for (launch, end of onboarding): a key
    /// source that refuses then opens nothing, because the global shortcut is optional.
    public func start(routingIfRefused: Bool = true) {
        keys.onEvent = { [weak self] event in
            guard let self else { return }
            handle(event, at: keys.eventTimestamp)
        }
        enabled = keys.start()
        if !enabled && routingIfRefused { routeToPermissions?() }
        startLiveForwarding()
    }
    public func shutdown() {
        enabled = false; cancel(); keys.stop(); keys.onEvent = nil
        liveTask?.cancel(); liveTask = nil
    }
    private func startLiveForwarding() {
        guard liveTask == nil else { return }
        let stream = audio.frames
        liveTask = Task { [weak self] in
            for await frame in stream {
                guard !Task.isCancelled, let self else { return }
                // The bounded stream may still hold frames from an earlier capture,
                // and the final drain at release is authoritative: forward only
                // frames produced by this held press.
                guard startedAt != nil, pendingToggleFinish == nil, state == .listening,
                      frame.timestamp >= captureOpenedAt else { continue }
                if !keys.allowsLiveFrames {
                    // Gesture recognition intentionally withholds these frames.
                    // Let the first eligible frame start forwarding even after
                    // the startup deadline; never replay provisional audio.
                    liveStartDeferred = true
                    continue
                }
                guard liveStartDeferred || frame.timestamp - captureOpenedAt < 0.5 || liveForwarded else { continue }
                liveStartDeferred = false
                liveForwarded = true
                onLiveFrame?(frame, operationID)
            }
        }
    }
    /// Preserve the stop press's timestamp, but do not submit while it could hide.
    private var pendingToggleFinish: TimeInterval?
    private var liveForwarded = false
    private var liveStartDeferred = false
    private var settingState = false
    /// Runtime/Face sets speaking before playback starts. Leaving listening cancels capture.
    public func setState(_ state: AppState) {
        // Internal cancel() on a state transition is not a user cancellation.
        settingState = true; defer { settingState = false }
        if state != .listening { cancel() }
        self.state = state; onChange?()
    }
    /// A delayed completion may only close the operation and phase that created it.
    @discardableResult
    public func complete(operation: UInt64, state expectedState: AppState) -> Bool {
        guard operation == operationID, state == expectedState,
              expectedState == .thinking || expectedState == .speaking else { return false }
        // A played-back completion is not cancellation. Invoking stopPlayback
        // here would turn the renderer's successful receipt into barge-in.
        operationID &+= 1; state = .idle; onChange?()
        return true
    }
    public func handle(_ event: PushToTalkKeyEvent, at timestamp: TimeInterval? = nil) {
        if case .press = event, suppressed || consumeKeyPress?() == true { return }
        if case .press = event, let permissionProvider { permissions = permissionProvider() }
        switch event {
        case .permissionDenied:
            enabled = false; cancel(); routeToPermissions?()
        case .cancelled: cancel()
        case .otherKey:
            // Not a capture from the Talk button, one that runs on after the key
            // was released, or a request that this press just stopped and sent.
            if pressOwnsCapture { cancel() }
        case .release:
            keyDown = false; pressOwnsCapture = false
            if mode == .hold { finish(at: timestamp) }
        case .press:
            guard enabled, !keyDown else { return }
            keyDown = true
            if mode == .toggle && startedAt != nil {
                if keys.allowsLiveFrames { finish(at: timestamp) }
                else { pendingToggleFinish = timestamp ?? now() }
                return
            }
            guard startedAt == nil else { return }
            guard permissions.canUseGlobalPushToTalk else { routeToPermissions?(); return }
            guard state != .onboarding else { routeToPermissions?(); return }
            beginCapture(at: timestamp ?? now())
            pressOwnsCapture = startedAt != nil
        }
    }
    /// Toggle capture from on-screen UI (Talk button). Needs only the microphone grant, never
    /// Input Monitoring, so it works when the global push-to-talk key is unavailable.
    public func toggleUICapture(at timestamp: TimeInterval? = nil) {
        if suppressed || consumeKeyPress?() == true { return }
        if let permissionProvider { permissions = permissionProvider() }
        if startedAt != nil { finish(at: timestamp); return }
        guard permissions.microphone == .granted, state != .onboarding else { routeToPermissions?(); return }
        uiCaptureActive = true
        beginCapture(at: timestamp ?? now())
        if startedAt == nil { uiCaptureActive = false }
    }
    private func beginCapture(at pressTime: TimeInterval) {
        operationID &+= 1
        onMilestone?(.keyDown)
        let wasSpeaking = state == .speaking
        // A new capture also fences replies pending synthesis or between
        // chunks. Only actual speaking emits a barge-in MESSAGE.
        stopPlayback?()
        if wasSpeaking {
            output.yield(.bargeIn(timestamp: now()))
        }
        willStartCapture?()
        captureOpenedAt = now(); liveForwarded = false
        liveStartDeferred = !keys.allowsLiveFrames
        do { try audio.start() }
        catch {
            _ = audio.stop(); state = .error; onChange?(); return
        }
        startedAt = pressTime; elapsed = 0; state = .listening
        onMilestone?(.captureStart)
        playStartSound?(); onChange?()
        timer?.cancel()
        timer = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(50))
                guard !Task.isCancelled, self != nil else { return }
                self?.tick()
            }
        }
    }
    public func tick() {
        if let permissionProvider { permissions = permissionProvider() }
        guard let startedAt else { return }
        if audio.captureFailed { cancel(); state = .error; onChange?(); return }
        if let stopTime = pendingToggleFinish {
            // A second Option press cancels instead. A lone stop tap (or an
            // interrupted/long press) commits only after recognition has ended.
            if keys.allowsLiveFrames { finish(at: stopTime) }
            return
        }
        elapsed = min(120, max(0, now() - startedAt))
        if elapsed >= 120 { finish() } else { onChange?() }
    }
    public func cancel() {
        operationID &+= 1
        let wasSpeaking = state == .speaking
        timer?.cancel(); timer = nil
        if startedAt != nil { _ = audio.stop() }
        let wasActive = state == .listening || state == .thinking || wasSpeaking
        if wasActive { state = .idle }
        startedAt = nil; pendingToggleFinish = nil; elapsed = 0
        keyDown = false; pressOwnsCapture = false; uiCaptureActive = false; onChange?()
        if wasActive && !settingState { onCancel?() }
        if wasSpeaking { stopPlayback?() }
    }
    private func finish(at timestamp: TimeInterval? = nil) {
        guard let start = startedAt else { return }
        timer?.cancel(); timer = nil; startedAt = nil; pendingToggleFinish = nil
        pressOwnsCapture = false; uiCaptureActive = false
        let end = min(timestamp ?? now(), start + 120)
        onMilestone?(.keyUp)
        let captured = audio.stop()
        if audio.captureFailed { state = .error; onChange?(); return }
        elapsed = max(0, end - start)
        guard elapsed >= 0.250 else { state = .idle; onChange?(); return }
        // A press this long outlasts any cold start, so a capture without a single sample
        // (silence still has samples) means the microphone delivered nothing: say so, and
        // don't resume the same graph on the next press.
        if elapsed >= 2, captured.allSatisfy({ $0.samples.isEmpty }) {
            audio.discardParkedGraph(); state = .error; onChange?(); return
        }
        // Trim any device callback that crosses the hard deadline.
        let frames = captured.compactMap { frame -> PCMFrame? in
            guard frame.sampleRate.isFinite, frame.sampleRate > 0, frame.timestamp < end else { return nil }
            let count = min(frame.samples.count, Int(max(0, (end - frame.timestamp) * frame.sampleRate)))
            return PCMFrame(samples: Array(frame.samples.prefix(count)), sampleRate: frame.sampleRate, timestamp: frame.timestamp)
        }
        guard frames.contains(where: { !$0.samples.isEmpty }) else {
            state = .idle; onChange?(); return
        }
        state = .thinking
        output.yield(.utterance(Utterance(operationID: operationID, frames: frames, startedAt: start, endedAt: end)))
        onChange?()
    }
}

import Foundation
import FaceMac
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// App-owned media coordinator. Capture is exclusively owned by PushToTalk;
/// this object can warm a socket but cannot start a microphone or execute tools.
@MainActor public final class RealtimeVoiceSession {
    public typealias SocketFactory = (URLRequest, @escaping @MainActor (String) -> Void, @escaping @MainActor () -> Void) -> any RealtimeSocket
    public var onEvent: ((SpeechSessionEvent) -> Void)?
    public var onFence: ((UUID) -> Void)?
    public var onAudio: (([PCMFrame]) throws -> Void)?
    public var onAudioEnd: (() -> Void)?
    public var onStopAudio: (() -> Void)?
    public var onRoute: ((VoiceRoute, String?) -> Void)?
    public var onFallback: ((Utterance) -> Void)?
    public var onReady: (() -> Void)?
    public var onTurnFinished: (() -> Void)?
    public let manager: RealtimeSessionManager
    private let sockets: SocketFactory
    private var openai: OpenAIRealtimeTransport?
    private var gemini: GeminiLiveTransport?
    private var bridge: FaceWorkBridge?
    private var connecting: Task<Void, Never>?
    private var deadline: Task<Void, Never>?
    private var generation = UUID()
    public var incarnation: UUID { generation }
    private var ready = false
    public var requiresSessionAdmission = false
    private var admittedSession: String?
    private var openCompletion: ((Bool) -> Void)?
    private var admissionDeadline: Task<Void, Never>?
    private var settingUp = false
    public var isTurnActive: Bool { turn != nil }
    private var turn: UInt64?
    private var pending: Utterance?
    private var began = false
    private var submitted = false
    private var utteranceID: String?
    private var pendingBarge: SpeechSessionEvent?
    private var stream = NativeIDs().next()
    private var rendered: Int64 = 0
    private var rendering = false
    private var stoppingForBarge = false
    private var outputItem: String?
    private var calls: Set<String> = []
    public private(set) var route: VoiceRoute = .localMac
    public init(manager: RealtimeSessionManager, sockets: @escaping SocketFactory = { request, text, close in
        URLSessionRealtimeSocket(request: request, onText: text, onClose: close)
    }) { self.manager = manager; self.sockets = sockets }
    public func warm() {
        guard connecting == nil, !ready, !settingUp else { return }
        let current = generation
        connecting = Task { [weak self] in
            guard let self else { return }
            let decision = await manager.select()
            guard generation == current, !Task.isCancelled else { return }
            connecting = nil; route = decision.route
            guard let token = decision.token else {
                let completion = openCompletion; openCompletion = nil; admittedSession = nil; completion?(false)
                onRoute?(route, decision.reason); finishPendingLocally(); return
            }
            let endpoint = token.url.flatMap { RealtimeTokenReceipt.endpoint($0, route: route) }
            if token.url != nil && endpoint == nil { failed(reason: "token_endpoint_invalid"); return }
            settingUp = true
            let request: URLRequest
            if route == .openaiRealtime {
                let transport = OpenAIRealtimeTransport(session: NativeIDs().next()); openai = transport
                bridge = FaceWorkBridge(transport: transport)
                request = OpenAIRealtimeTransport.request(token: token.token, model: token.model, endpoint: endpoint)
            } else {
                let transport = GeminiLiveTransport(session: NativeIDs().next()); gemini = transport
                bridge = FaceWorkBridge(transport: transport)
                request = GeminiLiveTransport.request(token: token.token, endpoint: endpoint)
            }
            let socket = sockets(request, { [weak self] text in
                guard let self, generation == current else { return }; receive(text)
            }, { [weak self] in
                guard let self, generation == current else { return }; failed(reason: "connection_lost")
            })
            let instructions = "You are Softmax. Speak briefly. Tools propose work, not proof of success. Report only verified results. Never claim an app action happened merely because work started."
            openai?.attach(socket, instructions: instructions, voice: nil)
            gemini?.attach(socket, model: token.model, instructions: instructions)
            deadline = Task { [weak self] in
                do { try await Task.sleep(for: .seconds(10)) } catch { return }
                guard let self, generation == current, !ready else { return }
                failed(reason: "setup_timeout")
            }
        }
    }
    public func begin(operation: UInt64) {
        // Expired grants/tokens are not reused simply because a socket is warm.
        if ready && !manager.tokenStillUsable(margin: 0) { close() }
        turn = operation; pending = nil; began = false; submitted = false; admittedSession = nil
        utteranceID = NativeIDs().next()
        admissionDeadline?.cancel()
        if requiresSessionAdmission && (manager.preferred == .openaiRealtime || manager.preferred == .geminiLive) {
            let current = generation
            admissionDeadline = Task { [weak self] in
                do { try await Task.sleep(for: .seconds(10)) } catch { return }
                guard let self, generation == current, admittedSession == nil else { return }
                failed(reason: "session_admission_unavailable")
            }
        }
        if manager.preferred == .openaiRealtime || manager.preferred == .geminiLive {
            onEvent?(.start(utterance: utteranceID!, positionMs: 0))
        }
        if case .bargeIn(_, let stream, let item, let played, let position, let reflex)? = pendingBarge {
            onEvent?(.bargeIn(utterance: utteranceID!, stream: stream, item: item,
                             playedMs: played, positionMs: position, reflex: reflex))
            onEvent?(.position(stream: stream, item: item, playedMs: played, positionMs: position, state: "stopped"))
        }
        pendingBarge = nil
        if ready { beginProviderTurn() } else { warm() }
    }
    public func submit(_ utterance: Utterance) {
        guard turn == utterance.operationID else { return }
        pending = utterance
        if ready { sendPending() }
        else if route == .localMac || route == .text, connecting == nil { finishPendingLocally() }
    }
    private func beginProviderTurn() {
        guard !began, turn != nil else { return }
        began = true
        _ = openai?.beginTurn(positionMs: 0, utterance: utteranceID) ?? gemini?.beginTurn(positionMs: 0, utterance: utteranceID)
    }
    private func sendPending() {
        guard let pending, ready, !requiresSessionAdmission || admittedSession != nil else { return }
        self.pending = nil; submitted = true; beginProviderTurn()
        var encoder = RealtimePCMEncoder(rate: route == .geminiLive ? 16_000 : 24_000)
        for frame in pending.frames {
            // Bounded wire frames, independent of the capture callback's size.
            let data = encoder.encode(frame)
            for offset in stride(from: 0, to: data.count, by: 4800) {
                let chunk = data.subdata(in: offset..<min(data.count, offset + 4800))
                openai?.appendAudio(chunk); gemini?.appendAudio(chunk)
            }
        }
        openai?.commitTurn(); gemini?.commitTurn()
    }
    private func receive(_ text: String) {
        // Do not attribute a previous item's queued audio to a new item.
        // This bounded S1 renderer supports one provider item at a time.
        if rendering, let event = jsonObject(text),
           let item = event["item_id"] as? String, let outputItem, item != outputItem,
           ["response.output_audio.delta", "response.audio.delta"].contains(event["type"] as? String ?? "") {
            failed(reason: "overlapping_audio_items"); return
        }
        let output = openai?.receive(text) ?? gemini?.receive(text) ?? ProviderOutput()
        if output.failed { failed(reason: "provider_error"); return }
        if output.ready {
            settingUp = false; ready = true; deadline?.cancel(); deadline = nil
            onRoute?(route, nil); onReady?()
            let completion = openCompletion; openCompletion = nil; completion?(true)
            beginProviderTurn(); sendPending()
        }
        guard turn != nil else { return } // No unsolicited output while prewarming.
        for event in output.events {
            if case .toolCall(_, let call, _, _) = event { calls.insert(call) }
            onEvent?(event)
        }
        if output.providerInterrupted { onStopAudio?() }
        if let audio = output.audio {
            outputItem = output.providerItem; rendering = true
            do { try onAudio?(RealtimePCMEncoder.decode(audio)) }
            catch { failed(reason: "playback_unavailable"); return }
        }
        if output.outputFinished { onAudioEnd?(); onTurnFinished?() }
    }
    /// Absolute source-frame position from the existing native renderer.
    public func renderedFrames(_ frames: Int64) {
        let delta = max(0, frames - rendered); rendered = max(rendered, frames)
        openai?.rendered(frames: Int(delta)); gemini?.rendered(frames: Int(delta))
        if delta > 0 { position(state: "playing") }
    }
    public func playbackBegan() { rendered = 0 }
    public func playbackEnded(cancelled: Bool) {
        if rendering && !stoppingForBarge { position(state: cancelled ? "stopped" : "finished") }
        if !cancelled { openai?.playbackFinished(); gemini?.playbackFinished() }
        rendering = false; outputItem = nil
    }
    private func position(state: String) {
        guard let ledger = openai?.ledger ?? gemini?.ledger, let item = ledger.nativeItem else { return }
        onEvent?(.position(stream: stream, item: item, playedMs: ledger.playedMs,
                           positionMs: ledger.streamPositionMs, state: state))
    }
    public func interrupt() {
        // Caller samples/stops the renderer first; received bytes never count.
        stoppingForBarge = true
        onStopAudio?()
        let interrupted = utteranceID.flatMap {
            openai?.bargeIn(utterance: $0, stream: stream) ?? gemini?.bargeIn(utterance: $0, stream: stream)
        }
        // A fresh connection fences old responses and background work, including
        // provider callbacks for previously unseen call IDs after a new PTT press.
        close()
        stoppingForBarge = false; pendingBarge = interrupted
    }
    public func openSpeechSession(id: String, route requested: String, completion: @escaping (Bool) -> Void) {
        guard requested == manager.preferred.rawValue, turn != nil, admittedSession == nil || admittedSession == id else { completion(false); return }
        admittedSession = id; admissionDeadline?.cancel(); admissionDeadline = nil
        if ready { completion(true); sendPending() }
        else { openCompletion = completion; warm() }
    }
    public func closeSpeechSession(id: String) -> Bool {
        guard admittedSession == id else { return false }; close(); return true
    }
    public func toolResult(call: String, status: String, value: [String: Any]? = nil) -> Bool {
        guard calls.contains(call) else { return false }
        return bridge?.toolResult(call: call, status: status, value: value) ?? false
    }
    public func workResult(call: String, status: String, value: [String: Any]) -> Bool {
        guard calls.contains(call) else { return false }
        return bridge?.workResult(call: call, status: status, value: value) ?? false
    }
    public func tick() {
        if ready && !manager.tokenStillUsable(margin: 0) { failed(reason: "token_expired") }
    }
    public func close() {
        onFence?(generation)
        admissionDeadline?.cancel(); admissionDeadline = nil
        let completion = openCompletion; openCompletion = nil; admittedSession = nil; completion?(false)
        generation = UUID(); connecting?.cancel(); connecting = nil; deadline?.cancel(); deadline = nil
        ready = false; settingUp = false; turn = nil; pending = nil; began = false; calls.removeAll(); bridge = nil
        if rendering { onStopAudio?() }
        rendering = false; outputItem = nil; pendingBarge = nil; stream = NativeIDs().next()
        openai?.close(); gemini?.close(); openai = nil; gemini = nil
    }
    private func failed(reason: String) {
        let retained = pending, operation = turn, hadSubmitted = submitted
        close(); route = manager.localSpeechAvailable ? .localMac : .text
        // Setup may fail WHILE the PTT key is down. Preserve that capture's
        // operation so its release reaches the explicit local fallback.
        if !hadSubmitted { turn = operation }
        onRoute?(route, reason)
        // Only retained, not-yet-submitted PTT audio may be retried locally.
        // Never replay a provider turn that could already have caused work.
        if let retained { onFallback?(retained) }
        else if hadSubmitted { onTurnFinished?() }
    }
    private func finishPendingLocally() {
        guard let pending else { return }; self.pending = nil; turn = nil
        onFallback?(pending)
    }
}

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
    /// A fragment of the spoken reply's transcript, for the PTT operation that asked.
    public var onReplyText: ((String, UInt64) -> Void)?
    public var onRoute: ((VoiceRoute, String?) -> Void)?
    public var onFallback: ((Utterance) -> Void)?
    public var onReady: (() -> Void)?
    /// A pre-warm obtained no token (hub not yet connected, offline, invalid): the
    /// owner must return WarmEars to cold so the next activity/hub-connect re-warms.
    public var onWarmFailed: (() -> Void)?
    public var onTurnFinished: (() -> Void)?
    /// The provider failed after taking a turn that cannot be retried; follows `onTurnFinished`.
    public var onTurnLost: (() -> Void)?
    /// Transcription-only mode: the provider's final transcript for the operation.
    public var onTranscript: ((String, UInt64) -> Void)?
    public var onPartialTranscript: ((String, UInt64) -> Void)?
    /// Final user utterance transcript for the operation across both realtime and transcription-only modes.
    public var onFinalTranscript: ((String, UInt64) -> Void)?
    /// The provider socket was retired or closed by the session itself (not an owner close).
    public var onSocketClosed: (() -> Void)?
    /// Redacted one-line milestone diagnostics (names and millisecond offsets only).
    public var onTiming: ((String) -> Void)?
    public private(set) var timing: TurnTimingRecorder
    public let manager: RealtimeSessionManager
    private let sockets: SocketFactory
    private var openai: OpenAIRealtimeTransport?
    private var gemini: GeminiLiveTransport?
    private var bridge: FaceWorkBridge?
    private var nativeMedia: (any RealtimeNativeMedia)?
    private var nativeRetire: (() -> Void)?
    private var nativeFactory: ((EphemeralRealtimeToken, String) async throws -> any RealtimeNativeMedia)?
    /// Explicit native selection only. No automatic renewal or socket adoption.
    public func selectNativeMedia(retire: @escaping () -> Void, _ factory: @escaping (EphemeralRealtimeToken, String) async throws -> any RealtimeNativeMedia) {
        close(); nativeRetire = retire; nativeFactory = factory
    }
    public func clearNativeMedia() { close(); nativeFactory = nil; nativeRetire = nil }
    public func receiveNative(_ text: String) {
        guard nativeMedia != nil else { return }; receive(text)
    }
    private var connecting: Task<Void, Never>?
    private var deadline: Task<Void, Never>?
    private var generation = UUID()
    public var incarnation: UUID { generation }
    private var ready = false
    /// Streaming ASR only: the provider returns a transcript, never a spoken reply.
    public var transcriptionOnly = false {
        didSet { if transcriptionOnly != oldValue { close() } }
    }
    /// Read when a socket opens. Nil leaves the language to the provider.
    public var language = VoiceLanguage.preferred()
    public var isReady: Bool { ready }
    var networkPath: VoiceNetworkPath?
    var canRetireForNetworkChange: Bool {
        (ready || connecting != nil || settingUp) && pending == nil && committed == nil && !submitted
    }
    private var committed: Utterance?
    private var commitDeadline: Task<Void, Never>?
    private var isIdleWarmSocket: Bool { ready && turn == nil && pending == nil && committed == nil && !submitted }
    public static func usesTextTurns(remote: Bool, delegatesLiveVoiceToFace: Bool) -> Bool {
        remote && !delegatesLiveVoiceToFace
    }
    public var requiresSessionAdmission = false
    public private(set) var admittedSession: String?
    public var onSessionClosed: ((String) -> Void)?
    private var responseActive = false
    private var injectionPlayback = false
    private var discardingResponse = false
    /// Gemini follows `interrupted` with a `turnComplete` for the old turn.
    private var staleTurnComplete = false
    private var injections: [(String, RealtimeInjectionMode)] = []
    private var injectionIDs: [String] = []
    private var openCompletion: ((Bool) -> Void)?
    private var admissionDeadline: Task<Void, Never>?
    private var settingUp = false
    public var isTurnActive: Bool { turn != nil }
    public var hasReplyInFlight: Bool { (responseActive && !discardingResponse) || rendering }
    private var turn: UInt64?
    private var pending: Utterance?
    private var began = false
    private var submitted = false
    /// The reply arrived in full, so a later drop of the idle socket loses nothing.
    private var answered = false
    private var utteranceID: String?
    private var pendingBarge: SpeechSessionEvent?
    private var stream = NativeIDs().next()
    private var rendered: Int64 = 0
    private var rendering = false
    private var stoppingForBarge = false
    private var outputItem: String?
    private var calls: Set<String> = []
    // Live capture upload. Audio is never uploaded before the same admission gate
    // used for release-time submission. `uploadedSamples` is a contiguous source
    // sample cursor from the first captured frame; release sends only the rest.
    private var encoder: RealtimePCMEncoder?
    private var liveOrigin: Double?
    private var liveRate = 0.0
    private var liveSamples = 0
    private var uploadedSamples = 0
    private var liveBuffer: [PCMFrame] = []
    private var liveStopped = false
    private static let maxLiveSamples = 24_000 * 120
    public private(set) var route: VoiceRoute = .localMac
    public init(manager: RealtimeSessionManager, timing: TurnTimingRecorder = TurnTimingRecorder(),
                sockets: @escaping SocketFactory = { request, text, close in
        URLSessionRealtimeSocket(request: request, onText: text, onClose: close)
    }) { self.manager = manager; self.timing = timing; self.sockets = sockets }
    /// Records a monotonic milestone once per turn and publishes the redacted line.
    public func mark(_ milestone: TurnTimingRecorder.Milestone) {
        let before = timing.marks
        timing.mark(milestone)
        if timing.marks != before { onTiming?(timing.diagnostics) }
    }
    public func warm() {
        guard nativeFactory == nil || turn != nil else { return }
        guard connecting == nil, !ready, !settingUp else { return }
        let current = generation
        connecting = Task { [weak self] in
            guard let self else { return }
            let decision = await manager.select()
            guard generation == current, !Task.isCancelled else { return }
            connecting = nil; route = decision.route
            guard let token = decision.token else {
                admissionDeadline?.cancel(); admissionDeadline = nil
                liveStopped = true; liveBuffer = []
                let completion = openCompletion; openCompletion = nil; admittedSession = nil; completion?(false)
                onRoute?(route, decision.reason); onWarmFailed?(); finishPendingLocally(); return
            }
            let formatter = DateFormatter()
            formatter.locale = Locale(identifier: "en_US_POSIX")
            formatter.timeZone = .current
            formatter.dateFormat = "yyyy-MM-dd HH:mm:ss ZZZZZ"
            let localTime = "Current local date/time at session start: \(formatter.string(from: Date())) (\(TimeZone.current.identifier)). Use this timezone for temporal questions."
            let context = [localTime, language?.instruction].compactMap { $0 }.joined(separator: " ")
            if let nativeFactory {
                settingUp = true
                let id = NativeIDs().next()
                do {
                    let media = try await nativeFactory(token, id)
                    guard generation == current, !Task.isCancelled else { media.retire(); return }
                    nativeMedia = media; settingUp = true
                    if route == .openaiRealtime { openai = OpenAIRealtimeTransport(session: id, browserOnly: true) }
                    else { gemini = GeminiLiveTransport(session: id, browserOnly: true) }
                    // Authenticated startup precedes the first observation.
                    if let utteranceID, turn != nil { onEvent?(.start(utterance: utteranceID, positionMs: 0)) }
                    media.enqueue(.setup(model: token.model, instructions: "You are Babybear, a warm, concise spoken desktop companion. Tools propose bounded browser work, not proof of success. Report only verified results. \(context)"))
                } catch {
                    guard generation == current, !Task.isCancelled else { return }
                    failed(reason: "native_browser_start_refused")
                }
                return
            }
            let endpoint = token.url.flatMap { RealtimeTokenReceipt.endpoint($0, route: route) }
            if token.url != nil && endpoint == nil { failed(reason: "token_endpoint_invalid"); return }
            settingUp = true
            let request: URLRequest
            if route == .openaiRealtime {
                let transport = OpenAIRealtimeTransport(session: NativeIDs().next(), transcriptionOnly: transcriptionOnly); openai = transport
                bridge = FaceWorkBridge(transport: transport)
                request = OpenAIRealtimeTransport.request(token: token.token, model: token.model, endpoint: endpoint)
            } else {
                let transport = GeminiLiveTransport(session: NativeIDs().next(), transcriptionOnly: transcriptionOnly); gemini = transport
                bridge = FaceWorkBridge(transport: transport)
                request = GeminiLiveTransport.request(token: token.token, endpoint: endpoint)
            }
            let socket = sockets(request, { [weak self] text in
                guard let self, generation == current else { return }; receive(text)
            }, { [weak self] in
                guard let self, generation == current else { return }
                if isIdleWarmSocket { close(); onSocketClosed?() } else { failed(reason: "connection_lost") }
            })
            let instructions = "You are Babybear, a warm, concise spoken desktop companion. Speak briefly. Tools propose work, not proof of success. Report only verified results. Never claim an app action happened merely because work started. \(context)"
            openai?.attach(socket, instructions: instructions, voice: nil, transcriptionModel: token.model, language: language)
            gemini?.attach(socket, model: token.model, instructions: instructions, language: language)
            deadline = Task { [weak self] in
                do { try await Task.sleep(for: .seconds(10)) } catch { return }
                guard let self, generation == current, !ready else { return }
                failed(reason: "setup_timeout")
            }
        }
    }
    public func begin(operation: UInt64) {
        // Expired grants/tokens are not reused simply because a socket is warm.
        if ready && !manager.tokenStillUsable(margin: 15) { close() }
        commitDeadline?.cancel(); commitDeadline = nil; committed = nil; submitted = false
        turn = operation; pending = nil; began = false; submitted = false; answered = false
        resetLive()
        utteranceID = NativeIDs().next()
        admissionDeadline?.cancel()
        if requiresSessionAdmission && admittedSession == nil && (manager.preferred == .openaiRealtime || manager.preferred == .geminiLive) {
            let current = generation
            admissionDeadline = Task { [weak self] in
                do { try await Task.sleep(for: .seconds(10)) } catch { return }
                guard let self, generation == current, admittedSession == nil else { return }
                failed(reason: "session_admission_unavailable")
            }
        }
        if (nativeFactory == nil || nativeMedia != nil), manager.preferred == .openaiRealtime || manager.preferred == .geminiLive {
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
    /// Newer speech replaces the current input. Self-segmenting capture can start an utterance while
    /// the provider is still connecting: nothing to cancel there, and `cancelTurn` would close the setup.
    public func replaceTurn(operation: UInt64) {
        // An expiring socket is renewed by `begin`; cancelling on it first would report it lost.
        if ready && !manager.tokenStillUsable(margin: 15) { close() }
        else if hasReplyInFlight { interrupt() }
        else if ready { cancelTurn() }
        begin(operation: operation)
    }
    public func submit(_ utterance: Utterance) {
        guard turn == utterance.operationID else { return }
        pending = utterance
        if ready { sendPending() }
        else if route == .localMac || route == .text, connecting == nil { finishPendingLocally() }
    }
    private func beginProviderTurn() {
        guard !began, turn != nil, !discardingResponse else { return }
        began = true
        nativeMedia?.enqueue(.begin)
        _ = openai?.beginTurn(positionMs: 0, utterance: utteranceID) ?? gemini?.beginTurn(positionMs: 0, utterance: utteranceID)
    }
    private func resetLive() {
        encoder = nil; liveOrigin = nil; liveRate = 0; liveSamples = 0; uploadedSamples = 0
        liveBuffer = []; liveStopped = false
    }
    // Gemini cancels generation through server VAD on new audio, not a cancel
    // command. Permit interruption input while draining old output, but do not
    // begin/commit the replacement provider turn until the old terminal event:
    // its tracker, text, tools and playback must not acquire the new attribution.
    private var mayUpload: Bool {
        // Gemini's server VAD needs new microphone audio to interrupt the old
        // reply. Keep its output fenced, but let admitted input reach the socket.
        // beginProviderTurn/sendPending still wait for the old reply's terminal
        // frame so its completion cannot be attributed to the new turn.
        ready && (!discardingResponse || (gemini != nil && !transcriptionOnly && nativeFactory == nil))
            && turn != nil && !submitted && (route == .openaiRealtime || route == .geminiLive)
            && (!requiresSessionAdmission || admittedSession != nil)
    }
    /// A live PCM frame from the existing PushToTalk/FaceAudioKit capture while the
    /// key is still down. Frames wait (bounded) until the provider is ready and the
    /// SDK admitted the session; a gap or rate change stops live upload and the
    /// authoritative release utterance supplies the rest from the cursor.
    public func liveFrame(_ frame: PCMFrame, operation: UInt64) {
        guard turn == operation, !submitted, pending == nil, !liveStopped,
              manager.preferred == .openaiRealtime || manager.preferred == .geminiLive,
              frame.sampleRate.isFinite, frame.sampleRate > 0, !frame.samples.isEmpty else { return }
        if liveOrigin == nil { liveOrigin = frame.timestamp; liveRate = frame.sampleRate }
        let expected = liveOrigin! + Double(liveSamples) / liveRate
        guard frame.sampleRate == liveRate, abs(frame.timestamp - expected) <= 1.5 / liveRate,
              liveSamples + frame.samples.count <= Self.maxLiveSamples else {
            liveStopped = true; liveBuffer = []; return
        }
        liveSamples += frame.samples.count
        liveBuffer.append(frame)
        flushLive()
    }
    private func flushLive() {
        guard mayUpload, !liveBuffer.isEmpty else { return }
        beginProviderTurn()
        let frames = liveBuffer; liveBuffer = []
        for frame in frames { upload(frame) }
    }
    private func upload(_ frame: PCMFrame) {
        if encoder == nil { encoder = RealtimePCMEncoder(rate: route == .geminiLive ? 16_000 : 24_000) }
        let data = encoder!.encode(frame)
        uploadedSamples += frame.samples.count
        mark(.firstUpload)
        // Bounded wire frames, independent of the capture callback's size.
        for offset in stride(from: 0, to: data.count, by: 4800) {
            let chunk = data.subdata(in: offset..<min(data.count, offset + 4800))
            nativeMedia?.enqueue(.audio(chunk))
            openai?.appendAudio(chunk); gemini?.appendAudio(chunk)
        }
    }
    private func sendPending() {
        guard let pending, ready, !requiresSessionAdmission || admittedSession != nil else { return }
        // Live frames and the authoritative capture must share one origin, or the
        // already-uploaded prefix is misaligned. On OpenAI (which supports clearing
        // its input buffer), clear and re-upload the full authoritative capture
        // instead of tearing down the socket and falling back to local speech.
        if let origin = liveOrigin, uploadedSamples > 0,
           pending.frames.first.map({ abs($0.timestamp - origin) > 1.5 / max($0.sampleRate, 1) }) ?? true {
            if transcriptionOnly, let openai, nativeMedia == nil, !discardingResponse {
                openai.clearInput()
                encoder = nil; uploadedSamples = 0; liveOrigin = nil; liveBuffer = []
            } else {
                failed(reason: "live_audio_misaligned"); return
            }
        }
        if discardingResponse {
            // Release may beat the interruption acknowledgement. Upload the
            // authoritative remainder too (without duplicating the live prefix),
            // but defer commit and new response ownership until the drain ends.
            if mayUpload { uploadPendingFrames(pending); liveBuffer = [] }
            return
        }
        if transcriptionOnly { committed = pending }
        self.pending = nil; submitted = true; responseActive = !transcriptionOnly; liveBuffer = []; beginProviderTurn()
        uploadPendingFrames(pending)
        openai?.commitTurn(); gemini?.commitTurn()
        nativeMedia?.enqueue(.commit)
        if transcriptionOnly {
            let current = generation
            commitDeadline?.cancel()
            commitDeadline = Task { [weak self] in
                do { try await Task.sleep(for: .seconds(6)) } catch { return }
                guard let self, generation == current, turn != nil, committed != nil else { return }
                failed(reason: "transcription_timeout")
            }
        }
    }
    private func uploadPendingFrames(_ pending: Utterance) {
        // Release uploads only the not-yet-uploaded remainder: no duplicate audio.
        var skip = uploadedSamples
        for frame in pending.frames {
            if skip >= frame.samples.count { skip -= frame.samples.count; continue }
            let rest = skip == 0 ? frame
                : PCMFrame(samples: Array(frame.samples.dropFirst(skip)), sampleRate: frame.sampleRate,
                           timestamp: frame.timestamp + Double(skip) / frame.sampleRate)
            skip = 0
            upload(rest)
        }
    }
    private func receive(_ text: String) {
        if staleTurnComplete, let message = jsonObject(text) {
            let content = message["serverContent"] as? [String: Any]
            if content?["modelTurn"] != nil || message["toolCall"] != nil { staleTurnComplete = false }
            else if content?["turnComplete"] as? Bool == true {
                staleTurnComplete = false
                // Only a bare completion is the old turn's: one carrying reply
                // text ends the new reply. A transcription alone may arrive late.
                if content?["outputTranscription"] == nil { return }
            }
        }
        // Cancelled response fragments are drained before any item-overlap checks.
        if discardingResponse {
            let output = openai?.receive(text) ?? gemini?.receive(text) ?? ProviderOutput()
            if output.failed { failed(reason: "provider_error"); return }
            if output.outputFinished || output.providerInterrupted {
                discardingResponse = false; responseActive = false
                if !output.outputFinished, let gemini { staleTurnComplete = true; gemini.retireInterruptedTurn() }
                beginProviderTurn(); flushLive(); sendPending(); flushInjections()
            }
            return
        }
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
            beginProviderTurn(); flushLive(); sendPending()
        }
        guard turn != nil || (admittedSession != nil && (injectionPlayback || responseActive)) else { return } // No unsolicited prewarm output.
        if let turn {
            for event in output.events {
                switch event {
                case .partial(_, _, let text): onPartialTranscript?(text, turn)
                case .end(_, _, let text, _): onFinalTranscript?(text, turn)
                default: break
                }
            }
        }
        if transcriptionOnly {
            for event in output.events { onEvent?(event) }
            if let transcript = output.completedTranscript, submitted, let activeOp = turn {
                commitDeadline?.cancel(); commitDeadline = nil
                turn = nil; committed = nil; began = false; submitted = false
                mark(.transcript)
                onTranscript?(transcript, activeOp)
            }
            return
        }
        for event in output.events {
            if case .toolCall(_, let call, _, _) = event { calls.insert(call) }
            onEvent?(event)
        }
        if output.providerInterrupted { onStopAudio?() }
        if let text = output.replyText, let turn { onReplyText?(text, turn) }
        if let audio = output.audio {
            outputItem = output.providerItem; rendering = true; mark(.firstAudio)
            do { try onAudio?(RealtimePCMEncoder.decode(audio)) }
            catch { failed(reason: "playback_unavailable"); return }
        }
        if output.outputFinished {
            answered = true; submitted = false; responseActive = false; onAudioEnd?(); onTurnFinished?()
            if !rendering { injectionPlayback = false; flushInjections() }
        }
    }
    /// Absolute source-frame position from the existing native renderer.
    public func renderedFrames(_ frames: Int64) {
        let delta = max(0, frames - rendered); rendered = max(rendered, frames)
        openai?.rendered(frames: Int(delta)); gemini?.rendered(frames: Int(delta))
        if delta > 0 { position(state: "playing") }
    }
    public func playbackBegan() { rendered = 0 }
    /// A deferred renderer error has the same terminal behavior as onAudio throwing.
    public func playbackFailed() { failed(reason: "playback_unavailable") }
    public func playbackEnded(cancelled: Bool) {
        if rendering && !stoppingForBarge { position(state: cancelled ? "stopped" : "finished") }
        // Every playback on this Mac ends here, one per spoken chunk; only the provider's own audio is a whole reply.
        if !cancelled, rendering { mark(.playbackEnd) }
        if !cancelled { openai?.playbackFinished(); gemini?.playbackFinished() }
        rendering = false; outputItem = nil
        if !cancelled && !responseActive { injectionPlayback = false; flushInjections() }
    }
    private func position(state: String) {
        guard let ledger = openai?.ledger ?? gemini?.ledger, let item = ledger.nativeItem else { return }
        onEvent?(.position(stream: stream, item: item, playedMs: ledger.playedMs,
                           positionMs: ledger.streamPositionMs, state: state))
    }
    public func interrupt() {
        // Snapshot activity before synchronous renderer completion clears rendering.
        let interruptedUtterance = responseActive || rendering ? utteranceID : nil
        // Sample/stop before truncating; received bytes never count as played.
        stoppingForBarge = true
        mark(.bargeIn)
        onStopAudio?()
        let interrupted = interruptedUtterance.flatMap {
            openai?.bargeIn(utterance: $0, stream: stream) ?? gemini?.bargeIn(utterance: $0, stream: stream)
        }
        // Keep live session custody; discard the cancelled response until its terminal frame.
        cancelTurn()
        stoppingForBarge = false; pendingBarge = interrupted
    }
    public func openSpeechSession(id: String, route requested: String, completion: @escaping (Bool) -> Void) {
        guard requested == manager.preferred.rawValue, !transcriptionOnly, admittedSession == nil || admittedSession == id else { completion(false); return }
        admittedSession = id; admissionDeadline?.cancel(); admissionDeadline = nil
        if ready { completion(true); flushLive(); sendPending() }
        else { openCompletion = completion; warm() }
    }
    /// Called only after SDK admission. Queue overflow fails without dropping an accepted note.
    public func injectContext(session: String, eventID: String, text: String, mode: RealtimeInjectionMode) -> Bool {
        guard admittedSession == session, ready, !transcriptionOnly, nativeFactory == nil,
              manager.tokenStillUsable(margin: 5), (1...2048).contains(text.utf8.count) else { return false }
        if injectionIDs.contains(eventID) { return true }
        if mode != .passive && (responseActive || rendering || discardingResponse || (turn != nil && !submitted)) {
            guard injections.count < 16 else { return false }
            injections.append((text, .whenIdle))
            if mode == .interrupt {
                // Gemini has no response.cancel: drain/discard its old turn before injecting.
                cancelTurn()
            }
        } else {
            sendInjection(text, mode: mode)
        }
        injectionIDs.append(eventID)
        if injectionIDs.count > 128 { injectionIDs.removeFirst() }
        return true
    }
    private func sendInjection(_ text: String, mode: RealtimeInjectionMode) {
        if mode != .passive { injectionPlayback = true; responseActive = true }
        openai?.inject(text: text, mode: mode); gemini?.inject(text: text, mode: mode)
    }
    private func flushInjections() {
        guard ready, admittedSession != nil, !responseActive, !rendering, !discardingResponse,
              turn == nil || submitted || answered,
              !injections.isEmpty else { return }
        let next = injections.removeFirst(); sendInjection(next.0, mode: next.1)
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
        guard ready else { return }
        // Retire idle transport before begin() would reject its remaining token
        // lifetime. Never proactively replace a live turn.
        if isIdleWarmSocket, !manager.tokenStillUsable(margin: 15) {
            close(); onSocketClosed?()
        } else if !manager.tokenStillUsable(margin: 0) { failed(reason: "token_expired") }
    }
    /// Abandons input without retiring an admitted speech-to-speech socket.
    /// Text-only/transcription dirty turns retain the conservative close path.
    public func cancelTurn() {
        if turn == nil && pending == nil && committed == nil && !began && !submitted && !responseActive && !rendering && gemini?.activityOpen != true { return }
        let hadSubmitted = submitted
        let geminiDirty = gemini?.activityOpen == true
        admissionDeadline?.cancel(); admissionDeadline = nil
        commitDeadline?.cancel(); commitDeadline = nil
        if began && !hadSubmitted { openai?.clearInput() }
        turn = nil; pending = nil; committed = nil; began = false; submitted = false
        resetLive()
        if !transcriptionOnly && nativeFactory == nil && ready && manager.tokenStillUsable(margin: 5) {
            onStopAudio?()
            let hasActiveResponse = (responseActive || hadSubmitted) && !discardingResponse
            if !stoppingForBarge && hasActiveResponse { _ = openai?.bargeIn(utterance: utteranceID ?? stream, stream: stream) }
            if geminiDirty { gemini?.commitTurn() }
            discardingResponse = discardingResponse || responseActive || hadSubmitted || geminiDirty
            rendering = false; outputItem = nil; injectionPlayback = false
            if !discardingResponse { flushInjections() }
        } else if hadSubmitted || geminiDirty || !ready || !manager.tokenStillUsable(margin: 5) {
            close(); onSocketClosed?()
        }
    }
    public func close() {
        // Fence physical publication before asynchronous SDK cleanup.
        // Selection retains the pending owner BEFORE startup can suspend.
        nativeRetire?(); nativeMedia?.retire(); nativeMedia = nil
        admissionDeadline?.cancel(); admissionDeadline = nil
        commitDeadline?.cancel(); commitDeadline = nil; committed = nil; submitted = false
        let closed = admittedSession
        let completion = openCompletion; openCompletion = nil; admittedSession = nil; completion?(false)
        if let closed { onSessionClosed?(closed) }
        onFence?(generation)
        responseActive = false; injectionPlayback = false; discardingResponse = false; staleTurnComplete = false
        injections = []; injectionIDs = []
        generation = UUID(); connecting?.cancel(); connecting = nil; deadline?.cancel(); deadline = nil
        ready = false; settingUp = false; turn = nil; pending = nil; began = false; calls.removeAll(); bridge = nil
        resetLive()
        if rendering { onStopAudio?() }
        rendering = false; outputItem = nil; pendingBarge = nil; stream = NativeIDs().next()
        openai?.close(); gemini?.close(); openai = nil; gemini = nil
    }
    private func failed(reason: String) {
        let retained = pending, operation = turn, hadSubmitted = submitted
        let lost = submitted && !answered
        let committedTurn = transcriptionOnly ? committed : nil
        close(); route = manager.localSpeechAvailable ? .localMac : .text
        if nativeFactory != nil {
            route = .text; onRoute?(route, reason); onTurnFinished?()
            if lost { onTurnLost?() }
            return
        }
        liveStopped = true // the local path owns this capture; never restart live upload
        // Setup may fail WHILE the PTT key is down. Preserve that capture's
        // operation so its release reaches the explicit local fallback.
        if !hadSubmitted { turn = operation }
        onRoute?(route, reason)
        // Only retained, not-yet-submitted PTT audio may be retried locally.
        // Never replay a provider turn that could already have caused work.
        onSocketClosed?()
        if let fallback = retained ?? committedTurn { onFallback?(fallback) }
        else if hadSubmitted {
            onTurnFinished?()
            if lost { onTurnLost?() }
        }
    }
    private func finishPendingLocally() {
        admissionDeadline?.cancel(); admissionDeadline = nil
        guard let pending else { return }; self.pending = nil; committed = nil; turn = nil
        onFallback?(pending)
    }
}

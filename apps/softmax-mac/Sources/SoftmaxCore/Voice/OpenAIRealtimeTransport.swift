import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// Minimal text WebSocket seam so transports are testable without a network.
@MainActor public protocol RealtimeSocket: AnyObject {
    func send(_ text: String)
    func close()
    /// Best effort bounded drain for terminal control frames, not captured audio.
    func closeAfterSending()
}

public extension RealtimeSocket {
    func closeAfterSending() { close() }
}

/// URLSession-backed socket. The ephemeral token travels only in the request
/// header (OpenAI) or the constrained-endpoint query (Gemini); it is never logged.
@MainActor public final class URLSessionRealtimeSocket: RealtimeSocket {
    private let task: URLSessionWebSocketTask
    private let onText: @MainActor (String) -> Void
    private let onClose: @MainActor () -> Void
    public init(request: URLRequest, onText: @escaping @MainActor (String) -> Void, onClose: @escaping @MainActor () -> Void) {
        task = URLSession.shared.webSocketTask(with: request)
        self.onText = onText; self.onClose = onClose
        task.resume(); receiveLoop()
    }
    private func receiveLoop() {
        let task = self.task
        Task { @MainActor [weak self] in
            while true {
                let message: URLSessionWebSocketTask.Message
                do { message = try await task.receive() } catch { self?.onClose(); return }
                guard let self else { return }
                switch message {
                case .string(let text): self.onText(text)
                case .data(let data): self.onText(String(decoding: data, as: UTF8.self))
                @unknown default: break
                }
            }
        }
    }
    /// Sends are chained so frames reach the wire in call order (append
    /// before commit before response.create).
    private var sendChain: Task<Void, Never>?
    public func send(_ text: String) {
        let task = self.task, previous = sendChain
        sendChain = Task {
            await previous?.value
            do { try await task.send(.string(text)) }
            catch { onClose() }
        }
    }
    public func close() { task.cancel(with: .normalClosure, reason: nil) }
    public func closeAfterSending() {
        let task = self.task, pending = sendChain
        // Closing synchronously here would discard the queued cancel/truncate.
        // The caller fences all callbacks immediately; only socket teardown waits.
        let timeout = Task {
            do { try await Task.sleep(for: .seconds(1)) } catch { return }
            task.cancel(with: .goingAway, reason: nil)
        }
        Task {
            await pending?.value
            timeout.cancel()
            task.cancel(with: .normalClosure, reason: nil)
        }
    }
}

/// Tracks what the user has actually HEARD of each provider output item, from
/// rendered frames reported by FaceAudioKit playback, not from received bytes.
public struct HeardPlaybackLedger: Equatable, Sendable {
    public let sampleRate: Int
    public private(set) var providerItem: String?
    public private(set) var nativeItem: String?
    public private(set) var renderedFrames = 0
    public private(set) var streamPositionMs = 0
    public init(sampleRate: Int) { self.sampleRate = sampleRate }

    public var playedMs: Int { renderedFrames * 1000 / sampleRate }
    public var isPlaying: Bool { providerItem != nil }

    public mutating func begin(providerItem: String, nativeItem: String) {
        guard self.providerItem != providerItem else { return }
        self.providerItem = providerItem; self.nativeItem = nativeItem; renderedFrames = 0
    }
    /// Called from the playback render callback with frames actually rendered.
    public mutating func rendered(frames: Int) {
        guard isPlaying, frames > 0 else { return }
        let before = playedMs
        renderedFrames += frames
        streamPositionMs += playedMs - before
    }
    public mutating func finish() { providerItem = nil; nativeItem = nil; renderedFrames = 0 }
}

/// OpenAI Realtime (`wss://api.openai.com/v1/realtime`) speech-to-speech.
/// 24 kHz mono PCM16 both ways; push-to-talk commits turns explicitly (server
/// VAD disabled); barge-in truncates the item at exactly the heard `played_ms`.
@MainActor public final class OpenAIRealtimeTransport {
    public static let sampleRate = 24_000
    public static func request(token: String, model: String, endpoint: URL? = nil) -> URLRequest {
        var components = URLComponents(url: endpoint ?? URL(string: "wss://api.openai.com/v1/realtime")!, resolvingAgainstBaseURL: false)!
        // A transcription endpoint already carries `?intent=transcription`: keep it as is.
        if components.queryItems?.contains(where: { $0.name == "intent" }) != true {
            components.queryItems = [URLQueryItem(name: "model", value: model)]
        }
        var request = URLRequest(url: components.url!)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        return request
    }

    public let session: String
    private let ids: NativeIDs
    private let browserOnly: Bool
    public let transcriptionOnly: Bool
    private var turnAppendedBytes: Int = 0
    private var socket: RealtimeSocket?
    private var tracker = UtteranceTracker()
    private var calls: [String: String] = [:]  // provider call_id -> native call
    private var truncateQueued = false
    public private(set) var ledger = HeardPlaybackLedger(sampleRate: OpenAIRealtimeTransport.sampleRate)
    public private(set) var sent: Int = 0

    public init(session: String, ids: NativeIDs = NativeIDs(), browserOnly: Bool = false, transcriptionOnly: Bool = false) {
        self.session = session; self.ids = ids; self.browserOnly = browserOnly; self.transcriptionOnly = transcriptionOnly
    }

    public func attach(_ socket: RealtimeSocket, instructions: String, voice: String?,
                       transcriptionModel: String = "gpt-4o-transcribe", language: VoiceLanguage? = nil) {
        self.socket = socket
        var transcription = ["model": transcriptionOnly ? transcriptionModel : "gpt-4o-mini-transcribe"]
        if let language { transcription["language"] = language.code }
        if transcriptionOnly {
            send(["type": "session.update", "session": [
                "type": "transcription",
                "audio": ["input": [
                    "format": ["type": "audio/pcm", "rate": Self.sampleRate],
                    "transcription": transcription,
                    "turn_detection": NSNull()
                ] as [String: Any]]
            ] as [String: Any]])
            return
        }
        var audio: [String: Any] = [
            "input": ["format": ["type": "audio/pcm", "rate": Self.sampleRate], "turn_detection": NSNull(),
                      "transcription": transcription],
            "output": ["format": ["type": "audio/pcm", "rate": Self.sampleRate]]
        ]
        if let voice, var output = audio["output"] as? [String: Any] { output["voice"] = voice; audio["output"] = output }
        let tools = FaceToolSchema.declarations().map { d -> [String: Any] in
            var t = d; t["type"] = "function"; return t
        }
        send(["type": "session.update", "session": ["type": "realtime", "instructions": instructions,
                                                     "audio": audio, "tools": tools, "tool_choice": "auto"]])
    }

    /// PTT press: a new native utterance. The microphone is opened by the
    /// caller (PushToTalk/FaceAudioKit), never by this transport.
    public func beginTurn(positionMs: Int, utterance: String? = nil) -> SpeechSessionEvent {
        let id = utterance ?? ids.next()
        tracker.start(id)
        turnAppendedBytes = 0
        send(["type": "input_audio_buffer.clear"])
        return .start(utterance: id, positionMs: positionMs)
    }
    /// Drops audio buffered provider-side for the current turn (cancelled capture).
    public func clearInput() {
        turnAppendedBytes = 0
        send(["type": "input_audio_buffer.clear"])
    }
    public func appendAudio(_ pcm16: Data) {
        guard !pcm16.isEmpty else { return }
        turnAppendedBytes += pcm16.count
        send(["type": "input_audio_buffer.append", "audio": pcm16.base64EncodedString()])
    }
    /// PTT release: explicit commit, then ask for a response.
    public func commitTurn() {
        if transcriptionOnly {
            // The provider rejects commits under 100 ms (4800 bytes of 24 kHz PCM16).
            if turnAppendedBytes < 4800 {
                let pad = Data(count: 4800 - turnAppendedBytes)
                turnAppendedBytes += pad.count
                send(["type": "input_audio_buffer.append", "audio": pad.base64EncodedString()])
            }
            send(["type": "input_audio_buffer.commit"])
            return
        }
        send(["type": "input_audio_buffer.commit"])
        send(["type": "response.create"])
    }

    /// Barge-in: local reflex already stopped playback. Cancel generation and
    /// truncate the provider's item at exactly what was heard.
    public func bargeIn(utterance: String, stream: String) -> SpeechSessionEvent? {
        send(["type": "response.cancel"])
        guard let item = ledger.providerItem, let native = ledger.nativeItem else { return nil }
        let played = ledger.playedMs
        send(["type": "conversation.item.truncate", "item_id": item, "content_index": 0, "audio_end_ms": played])
        truncateQueued = true
        let event = SpeechSessionEvent.bargeIn(utterance: utterance, stream: stream, item: native,
                                               playedMs: played, positionMs: ledger.streamPositionMs, reflex: "stopped")
        ledger.finish()
        return event
    }

    public func rendered(frames: Int) { ledger.rendered(frames: frames) }
    public func playbackFinished() { ledger.finish() }

    /// Reply to a Face tool call (`started` ack or later result).
    public func toolResult(call nativeCall: String, output: [String: Any], respond: Bool) {
        guard let providerCall = calls.first(where: { $0.value == nativeCall })?.key else { return }
        send(["type": "conversation.item.create",
              "item": ["type": "function_call_output", "call_id": providerCall, "output": jsonText(output)]])
        if respond { send(["type": "response.create"]) }
    }
    /// Inject a completed intent.report so the voice can tell the user.
    public func inject(text: String) { inject(text: text, mode: .whenIdle) }
    public func inject(text: String, mode: RealtimeInjectionMode) {
        if mode == .interrupt { _ = bargeIn(utterance: session, stream: session) }
        send(["type": "conversation.item.create",
              "item": ["type": "message", "role": "system", "content": [["type": "input_text", "text": text]]]])
        if mode != .passive { send(["type": "response.create"]) }
    }

    public func close() {
        if truncateQueued { socket?.closeAfterSending() } else { socket?.close() }
        socket = nil; truncateQueued = false
    }

    /// Normalize one server event.
    public func receive(_ text: String) -> ProviderOutput {
        var out = ProviderOutput()
        guard let event = jsonObject(text), let type = event["type"] as? String else { return out }
        switch type {
        case "session.updated": out.ready = true
        case "error": out.failed = true
        case "conversation.item.input_audio_transcription.failed":
            if transcriptionOnly { out.failed = true }
        case "response.done":
            // Sent for every outcome; only `failed` means the provider could not answer.
            if (event["response"] as? [String: Any])?["status"] as? String == "failed" { out.failed = true }
            else { out.outputFinished = true }
        case "conversation.item.input_audio_transcription.delta":
            if let delta = event["delta"] as? String, let e = tracker.partial(delta: delta) { out.events.append(e) }
        case "conversation.item.input_audio_transcription.completed":
            if transcriptionOnly {
                let transcript = (event["transcript"] as? String) ?? ""
                if let e = tracker.end(final: transcript, positionMs: 0) { out.events.append(e) }
                out.completedTranscript = transcript
            } else if let e = tracker.end(final: event["transcript"] as? String, positionMs: ledger.streamPositionMs) {
                out.events.append(e)
            }
        case "response.output_audio_transcript.delta", "response.audio_transcript.delta":
            out.replyText = event["delta"] as? String
        case "response.output_audio.delta", "response.audio.delta":
            guard let b64 = event["delta"] as? String, let data = Data(base64Encoded: b64),
                  let item = event["item_id"] as? String else { break }
            if ledger.providerItem != item { ledger.begin(providerItem: item, nativeItem: ids.next()) }
            out.audio = data; out.providerItem = item
        case "response.function_call_arguments.done":
            guard let call = event["call_id"] as? String, let name = event["name"] as? String,
                  calls[call] == nil,
                  let raw = event["arguments"] as? String,
                  let args = FaceToolSchema.arguments(name: browserOnly && name == "face.do" ? "do" : name,
                    json: try? JSONSerialization.jsonObject(with: Data(raw.utf8))),
                  !browserOnly || name == "face.do" && args["app"] == "browser"
            else { break }
            let native = ids.next(); calls[call] = native
            out.events.append(.toolCall(session: session, call: native, name: name, arguments: args))
        default: break
        }
        return out
    }

    private func send(_ object: [String: Any]) { sent += 1; socket?.send(jsonText(object)) }
}

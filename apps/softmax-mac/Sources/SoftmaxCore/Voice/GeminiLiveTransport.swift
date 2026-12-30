import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// Google Gemini Live (`BidiGenerateContentConstrained`) speech-to-speech with
/// an ephemeral auth token. 16 kHz PCM16 in, 24 kHz PCM16 out. Push-to-talk
/// gates microphone audio locally; audioStreamEnd flushes each turn with server VAD enabled.
@MainActor public final class GeminiLiveTransport {
    public static let inputRate = 16_000
    public static let outputRate = 24_000
    public static let endpoint = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContentConstrained"

    public static func request(token: String, endpoint override: URL? = nil) -> URLRequest {
        var components = URLComponents(url: override ?? URL(string: endpoint)!, resolvingAgainstBaseURL: false)!
        components.queryItems = [URLQueryItem(name: "access_token", value: token)]
        return URLRequest(url: components.url!)
    }

    public let session: String
    private let ids: NativeIDs
    private let browserOnly: Bool
    public let transcriptionOnly: Bool
    public private(set) var activityOpen = false
    private var latestInterim: String = ""
    private var socket: RealtimeSocket?
    private var tracker = UtteranceTracker()
    private var calls: [String: (provider: String, name: String)] = [:]  // native -> provider
    private var seenProviderCalls: Set<String> = []
    private var outputTurn: Int = 0
    public private(set) var ledger = HeardPlaybackLedger(sampleRate: GeminiLiveTransport.outputRate)
    /// S2 seam: screen frames are refused until `screen.perception` is granted.
    public var screenFramesGranted = false

    public init(session: String, ids: NativeIDs = NativeIDs(), browserOnly: Bool = false, transcriptionOnly: Bool = false) {
        self.session = session; self.ids = ids; self.browserOnly = browserOnly; self.transcriptionOnly = transcriptionOnly
    }

    public func attach(_ socket: RealtimeSocket, model: String, instructions: String, language: VoiceLanguage? = nil) {
        self.socket = socket
        if transcriptionOnly {
            var transcription: [String: Any] = ["mode": "VERBATIM"]
            if let language { transcription["languageCodes"] = [language.tag] }
            send(["setup": [
                "model": model.hasPrefix("models/") ? model : "models/\(model)",
                "generationConfig": ["responseModalities": ["TEXT"]],
                "realtimeInputConfig": ["automaticActivityDetection": ["disabled": true]],
                "inputAudioTranscription": transcription
            ] as [String: Any]])
            return
        }
        send(["setup": [
            "model": model.hasPrefix("models/") ? model : "models/\(model)",
            "generationConfig": ["responseModalities": ["AUDIO"]],
            "systemInstruction": ["parts": [["text": instructions]]],
            "tools": [["functionDeclarations": FaceToolSchema.declarations()]],
            "inputAudioTranscription": [:] as [String: Any],
            "outputAudioTranscription": [:] as [String: Any]
        ] as [String: Any]])
    }

    public func beginTurn(positionMs: Int, utterance: String? = nil) -> SpeechSessionEvent {
        let id = utterance ?? ids.next()
        tracker.start(id)
        latestInterim = ""; activityOpen = false
        return .start(utterance: id, positionMs: positionMs)
    }
    public func appendAudio(_ pcm16: Data) {
        guard !pcm16.isEmpty else { return }
        if transcriptionOnly && !activityOpen {
            // Lazy activityStart: taps shorter than the first upload send no frames at all.
            send(["realtimeInput": ["activityStart": [:] as [String: Any]]])
            activityOpen = true
        }
        send(["realtimeInput": ["audio": ["data": pcm16.base64EncodedString(), "mimeType": "audio/pcm;rate=\(Self.inputRate)"]]])
    }
    public func commitTurn() {
        if transcriptionOnly {
            if !activityOpen {
                send(["realtimeInput": ["activityStart": [:] as [String: Any]]])
                send(["realtimeInput": ["audio": ["data": Data(count: 3200).base64EncodedString(),
                                                  "mimeType": "audio/pcm;rate=\(Self.inputRate)"]]])
            }
            send(["realtimeInput": ["activityEnd": [:] as [String: Any]]])
            activityOpen = false
            return
        }
        send(["realtimeInput": ["audioStreamEnd": true]])
    }

    /// On-demand JPEG frame on the same session (S2). Returns false (and sends
    /// nothing) unless screen perception has been explicitly granted.
    @discardableResult public func sendScreenFrame(jpeg: Data) -> Bool {
        guard screenFramesGranted, !jpeg.isEmpty else { return false }
        send(["realtimeInput": ["video": ["data": jpeg.base64EncodedString(), "mimeType": "image/jpeg"]]])
        return true
    }

    /// Barge-in: Gemini has no item truncation; server VAD on new audio interrupts
    /// generation. The heard position is still reported exactly.
    public func bargeIn(utterance: String, stream: String) -> SpeechSessionEvent? {
        guard ledger.isPlaying, let native = ledger.nativeItem else { return nil }
        let event = SpeechSessionEvent.bargeIn(utterance: utterance, stream: stream, item: native,
                                               playedMs: ledger.playedMs, positionMs: ledger.streamPositionMs, reflex: "stopped")
        ledger.finish()
        return event
    }
    public func rendered(frames: Int) { ledger.rendered(frames: frames) }
    public func playbackFinished() { ledger.finish() }
    /// The next reply needs its own item identity even before `turnComplete`.
    public func retireInterruptedTurn() { outputTurn += 1 }

    public func toolResult(call nativeCall: String, output: [String: Any]) {
        guard let entry = calls[nativeCall] else { return }
        send(["toolResponse": ["functionResponses": [["id": entry.provider, "name": entry.name, "response": output]]]])
    }
    public func inject(text: String) { inject(text: text, mode: .whenIdle) }
    public func inject(text: String, mode: RealtimeInjectionMode) {
        send(["clientContent": ["turns": [["role": "user", "parts": [["text": text]]]], "turnComplete": mode != .passive] as [String: Any]])
    }
    public func close() { socket?.close(); socket = nil }

    public func receive(_ text: String) -> ProviderOutput {
        var out = ProviderOutput()
        guard let message = jsonObject(text) else { return out }
        out.ready = message["setupComplete"] != nil
        out.failed = message["error"] != nil
        if transcriptionOnly, let content = message["serverContent"] as? [String: Any] {
            // Raw token deltas are concatenated verbatim: no per-chunk trimming, so leading
            // spaces and subword continuations ("Clear" + " hist" + "ory") survive.
            if let input = (content["inputTranscription"] as? [String: Any])?["text"] as? String,
               let e = tracker.partial(delta: input) { out.events.append(e) }
            if let interim = (content["interimInputTranscription"] as? [String: Any])?["text"] as? String {
                latestInterim = interim
            }
            // Only turnComplete finalizes; generationComplete may precede late transcription.
            if content["turnComplete"] as? Bool == true {
                let transcript = (!tracker.text.isEmpty ? tracker.text : latestInterim)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                if let e = tracker.end(final: transcript.isEmpty ? nil : transcript, positionMs: 0) { out.events.append(e) }
                latestInterim = ""; activityOpen = false
                out.completedTranscript = transcript
            }
            return out
        }
        if let content = message["serverContent"] as? [String: Any] {
            if let input = (content["inputTranscription"] as? [String: Any])?["text"] as? String,
               let e = tracker.partial(delta: input) { out.events.append(e) }
            if let parts = (content["modelTurn"] as? [String: Any])?["parts"] as? [[String: Any]] {
                // First model output closes the user's utterance (transcription is final).
                if let e = tracker.end(final: nil, positionMs: ledger.streamPositionMs) { out.events.append(e) }
                for part in parts {
                    guard let inline = part["inlineData"] as? [String: Any],
                          let b64 = inline["data"] as? String, let data = Data(base64Encoded: b64) else { continue }
                    let item = "turn-\(outputTurn)"
                    if ledger.providerItem != item { ledger.begin(providerItem: item, nativeItem: ids.next()) }
                    out.audio = (out.audio ?? Data()) + data
                    out.providerItem = item
                }
            }
            out.replyText = (content["outputTranscription"] as? [String: Any])?["text"] as? String
            if content["interrupted"] as? Bool == true { out.providerInterrupted = true }
            if content["turnComplete"] as? Bool == true {
                if let e = tracker.end(final: nil, positionMs: ledger.streamPositionMs) { out.events.append(e) }
                out.outputFinished = true
                outputTurn += 1
            }
        }
        if let calls = (message["toolCall"] as? [String: Any])?["functionCalls"] as? [[String: Any]] {
            if let e = tracker.end(final: nil, positionMs: ledger.streamPositionMs) { out.events.append(e) }
            for call in calls {
                guard let id = call["id"] as? String, let name = call["name"] as? String,
                      !seenProviderCalls.contains(id),
                      let args = FaceToolSchema.arguments(name: browserOnly && name == "face.do" ? "do" : name, json: call["args"]),
                      !browserOnly || name == "face.do" && args["app"] == "browser" else { continue }
                seenProviderCalls.insert(id)
                let native = ids.next(); self.calls[native] = (id, name)
                out.events.append(.toolCall(session: session, call: native, name: name, arguments: args))
            }
        }
        return out
    }

    private func send(_ object: [String: Any]) { socket?.send(jsonText(object)) }
}

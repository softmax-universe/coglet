import Foundation

/// Normalized `speech.*` envelopes (spec/capabilities/speech.md). Every
/// provider event becomes exactly one of these or nothing; raw audio and
/// credentials never appear here.
public enum SpeechSessionEvent: Equatable, Sendable {
    case start(utterance: String, positionMs: Int)
    case partial(utterance: String, revision: Int, text: String)
    case end(utterance: String, revision: Int, text: String, positionMs: Int)
    case position(stream: String, item: String, playedMs: Int, positionMs: Int, state: String)
    case bargeIn(utterance: String, stream: String, item: String, playedMs: Int, positionMs: Int, reflex: String)
    case toolCall(session: String, call: String, name: String, arguments: [String: String])

    public var kind: String {
        switch self {
        case .start: "speech.start"
        case .partial: "speech.partial"
        case .end: "speech.end"
        case .position: "speech.position"
        case .bargeIn: "speech.barge_in"
        case .toolCall: "speech.tool_call"
        }
    }
}

/// Fresh native 32-hex correlation IDs; provider IDs are mapped, never reused.
public struct NativeIDs: Sendable {
    public var next: @Sendable () -> String
    public init(next: @escaping @Sendable () -> String = {
        UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
    }) { self.next = next }
}

/// Allowlisted Face tools. Neither name nor arguments confer authority.
public enum FaceToolSchema {
    public static let allowed: [String: [String]] = [
        "do": ["app", "request"], "ask": ["question"], "remember": ["note"], "recall": ["query"]
    ]
    /// Complete, string-valued, exactly-keyed arguments only.
    public static func arguments(name: String, json: Any?) -> [String: String]? {
        guard let keys = allowed[name], let object = json as? [String: Any],
              Set(object.keys) == Set(keys) else { return nil }
        var out: [String: String] = [:]
        for key in keys {
            guard let value = object[key] as? String,
                  !value.trimmingCharacters(in: .whitespaces).isEmpty,
                  value.utf8.count <= 4096 else { return nil }
            out[key] = value
        }
        return out
    }

    /// Provider tool declarations (shared by both transports).
    public static func declarations() -> [[String: Any]] {
        func string(_ d: String) -> [String: Any] { ["type": "string", "description": d] }
        return [
            ["name": "do", "description": "Propose work for an authorized app on this Mac. The function stays pending until a verified terminal result; unavailable is not success.",
             "parameters": ["type": "object", "properties": ["app": string("app name"), "request": string("what to do")], "required": ["app", "request"]]],
            ["name": "ask", "description": "Ask an authorized agent a question, including recall when a scoped memory query route is installed. Report only the verified terminal answer; never infer recall from conversation text.",
             "parameters": ["type": "object", "properties": ["question": string("the question")], "required": ["question"]]],
            ["name": "remember", "description": "Request an actor-authorized memory write for the user. Only a verified terminal receipt proves the note was saved; unavailable means it was not confirmed.",
             "parameters": ["type": "object", "properties": ["note": string("the note")], "required": ["note"]]],
            ["name": "recall", "description": "Search the user's scoped memory index (Brain notes and remembered items) by keyword query. Report only the verified terminal matches.",
             "parameters": ["type": "object", "properties": ["query": string("search keywords")], "required": ["query"]]]
        ]
    }
}

/// Utterance bookkeeping shared by both normalizers: monotonically increasing
/// revisions, exactly one end, late partials dropped.
struct UtteranceTracker {
    private(set) var utterance: String?
    private(set) var revision = 0
    private(set) var text = ""
    private var closed = true

    mutating func start(_ id: String) { utterance = id; revision = 0; text = ""; closed = false }

    /// `delta` appends; `replace` sets the full hypothesis.
    mutating func partial(delta: String? = nil, replace: String? = nil) -> SpeechSessionEvent? {
        guard let id = utterance, !closed else { return nil }
        if let replace { text = replace } else if let delta { text += delta } else { return nil }
        revision += 1
        return .partial(utterance: id, revision: revision, text: text)
    }

    mutating func end(final: String?, positionMs: Int) -> SpeechSessionEvent? {
        guard let id = utterance, !closed else { return nil }
        closed = true
        revision += 1
        return .end(utterance: id, revision: revision, text: final ?? text, positionMs: positionMs)
    }
}

/// What the provider asked the app to do with one inbound message.
public struct ProviderOutput: Equatable, Sendable {
    public var events: [SpeechSessionEvent] = []
    /// Decoded PCM16 output audio for FaceAudioKit playback.
    public var audio: Data?
    /// Provider's own output item (OpenAI `item_id`), used for truncation.
    public var providerItem: String?
    /// Provider cut its own output (Gemini `interrupted`).
    public var providerInterrupted = false
    public var ready = false
    public var outputFinished = false
    public var failed = false
    /// Final transcript of a transcription-only turn (no model response follows).
    public var completedTranscript: String?
    /// A fragment of the spoken reply's own transcript.
    public var replyText: String?
    public init() {}
}

func jsonObject(_ text: String) -> [String: Any]? {
    guard let data = text.data(using: .utf8) else { return nil }
    return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
}

func jsonText(_ object: [String: Any]) -> String {
    let data = (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])) ?? Data("{}".utf8)
    return String(decoding: data, as: UTF8.self)
}

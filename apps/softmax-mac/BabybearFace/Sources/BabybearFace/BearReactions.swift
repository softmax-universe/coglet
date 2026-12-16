import Foundation

// feature: face.reactions
/// What the bear does for a voice event or a reply line: a Swift port of hub/server/reactions.py (design §5), so the
/// iPhone and Mac react to their own voice turns without a hub hop. `hub/tests/fixtures/reactions_parity.json`
/// (tools/face/gen_reactions_parity.py) is the parity fixture.
public struct BearReaction: Equatable, Sendable {
    public var state: String?
    public var beat: String?
    public var mood: String?
    public init(state: String? = nil, beat: String? = nil, mood: String? = nil) {
        self.state = state; self.beat = beat; self.mood = mood
    }
    public var isEmpty: Bool { state == nil && beat == nil && mood == nil }
}

public enum BearReactions {
    public static let beats: Set<String> = ["perk", "yes", "time", "lights", "oops", "question", "poke", "no", "wink", "dizzy"]
    public static let moods: Set<String> = ["happy", "laughing", "love", "surprised", "sad", "crying", "angry", "sleepy",
                                            "confused", "shy", "starstruck", "scared"]
    public static let storyChars = 90

    private static let positive: Set<String> = ["happy", "laughing", "love", "starstruck", "yes", "wink"]
    private static let negative: Set<String> = ["sad", "crying", "angry", "scared", "confused", "no", "dizzy"]
    static let contradicts: [String: Set<String>] = [
        "ack": negative, "time": negative, "lights": negative, "music": negative, "job": negative,
        "failure": positive, "link": positive, "stop": positive.union(negative),
        "question": ["angry", "crying", "yes", "no"],
        "story": ["crying", "angry", "dizzy", "confused", "no"], "answer": ["crying", "dizzy", "confused"],
    ]

    private static func rx(_ pattern: String) -> NSRegularExpression {
        try! NSRegularExpression(pattern: pattern, options: [.caseInsensitive])
    }
    private static let ap = "(?:'|’)"
    private static let clock = rx("^(?:(?:it\(ap)?s|it is|the time is|right now it\(ap)?s|now)\\s+)?(?:about\\s+)?\\d{1,2}(?::|\\.)\\d{2}"
                                  + "(?:\\s|\\u202f)*(?:[ap]\\.?m\\.?)?\\b")
    private static let ack = rx("^(?:yes|yep|yeah|yup|done|saved|noted|ok(?:ay)?|sure|got it|will do|all set|ready|thanks"
                                + "|thank you|you\(ap)re welcome|filed|sent|added|set|on|off|alright|of course|certainly"
                                + "|i\(ap)m here(?=[.!,]| and| if|$)|here(?=[.!]|$)"
                                + "|i\(ap)ve (?:set|sent|added|saved|turned|started|opened|stopped|paused|scheduled|noted|filed)"
                                + "|absolutely|perfect|great|good|stopped|cancell?ed|paused|updated|scheduled|reminder set|timer set"
                                + "|recorded|logged|booked|confirmed|understood|go ahead)\\b")
    private static let job = rx("^(?:on it|looking|working on it|checking|let me (?:check|look)|one (?:sec|moment)|give me a (?:sec|moment)"
                                + "|joining|opening|starting|searching|i\(ap)ll (?:check|look|find|get))\\b")
    private static let failure = rx("\\b(?:couldn\(ap)?t|can\(ap)?t|cannot|can not|unable|failed|not able|isn\(ap)t available"
                                    + "|unavailable|no longer|didn\(ap)t work|wasn\(ap)t able|went wrong|sorry|error|not working"
                                    + "|didn\(ap)t go through|(?:isn\(ap)t|not) responding"
                                    + "|don\(ap)t have access|doesn\(ap)t (?:support|exist)|not supported|timed out|not found)\\b")
    private static let link = rx("\\b(?:disconnected from|unavailable from|lost (?:the )?connection|reconnect(?:ed|ing)|offline|"
                                 + "connection (?:lost|dropped|renewed))\\b")
    private static let lights = rx("\\b(?:turned (?:on|off)|switched (?:on|off)|dimmed|brightened|brightness|lights? (?:are |is )?(?:on|off)"
                                   + "|lamp|lights?\\b.*\\b(?:on|off|set)|scene|garage door|blinds|thermostat (?:is )?set)\\b")
    private static let music = rx("^(?:now )?(?:playing|resum(?:ed|ing))\\b|\\b(?:is playing|now playing|started playing)\\b")
    private static let stopTone = rx("^\\[(?:stop tone|tone)\\]$")
    private static let sentenceEnd = rx("(?<=[.!?])\\s")
    private static let lightTools = rx("^(?:light\\.|switch\\.|scene\\.|cover\\.|climate\\.|fan\\.|ha[ _]|ha$|ha_|read (?:light|switch|cover|"
                                       + "climate)\\.|lights?\\b|scene\\b)")
    private static let musicTools = rx("^(?:music_play|play\\b|mix\\b|spotify|soundscape|media\\.play|default \\w+)")
    private static let volumeTools = rx("^(?:volume|louder|quieter|sound_control|stop \\w+|status \\w+)")

    private static func match(_ r: NSRegularExpression, _ s: String) -> Bool {
        r.firstMatch(in: s, range: NSRange(s.startIndex..., in: s)) != nil
    }
    private static func anchored(_ r: NSRegularExpression, _ s: String) -> Bool {
        r.firstMatch(in: s, options: [.anchored], range: NSRange(s.startIndex..., in: s)) != nil
    }

    /// Python `str.strip()`.
    private static func strip(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// The reply class of an assistant line: stop ack time job failure link lights music question story answer.
    public static func classify(_ raw: String?) -> String {
        let text = strip(raw ?? "")
        let count = text.unicodeScalars.count
        if text.isEmpty { return "answer" }
        if match(stopTone, text) { return "stop" }
        if count <= 60, match(link, text) { return "link" }
        var opening = text
        if let m = sentenceEnd.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)), let r = Range(m.range, in: text) {
            opening = String(text[..<r.lowerBound])
        }
        if match(failure, String(String.UnicodeScalarView(opening.unicodeScalars.prefix(140)))) { return "failure" }
        if text.hasSuffix("?") { return "question" }
        if anchored(job, text), count <= 70 { return "job" }
        if anchored(clock, text) { return "time" }
        if match(lights, text), count <= 140 { return "lights" }
        if match(music, text), count <= 140 { return "music" }
        if anchored(ack, text), count <= 100 { return "ack" }
        if count > storyChars { return "story" }
        return "answer"
    }

    static let classReaction: [String: BearReaction] = [
        "stop": .init(state: "sleep"), "ack": .init(beat: "yes"), "time": .init(beat: "time"), "job": .init(state: "working"),
        "failure": .init(beat: "oops"), "link": .init(beat: "oops"), "lights": .init(beat: "lights"), "music": .init(state: "music"),
        "question": .init(beat: "question"), "story": .init(state: "story"), "answer": .init(),
    ]

    /// `→ name · result` -> (name, ok).
    public static func parseTool(_ raw: String?) -> (name: String, ok: Bool) {
        var body = strip(raw ?? "")
        if body.hasPrefix("→") { body = strip(String(body.dropFirst())) }
        let parts = body.components(separatedBy: " · ").map(strip)
        let name = parts.first ?? ""
        let tail = Array(parts.dropFirst())
        let rest = tail.joined(separator: " · ").lowercased()
        let lname = name.lowercased()
        let failed = lname.hasPrefix("sound request failed") || lname.hasPrefix("failed")
            || tail.map { $0.lowercased() }.contains("failed")
            || rest.replacingOccurrences(of: " ", with: "").contains("\"ok\":false") || rest.contains("\"error\"")
            || rest.hasPrefix("error") || rest.hasPrefix("failed") || String(String.UnicodeScalarView(rest.unicodeScalars.prefix(40))).contains(" failed")
        return (name, !failed)
    }

    /// A tool line or result -> lights / music / oops / yes.
    public static func tool(name: String, ok: Bool) -> BearReaction {
        if !ok { return .init(beat: "oops") }
        if anchored(musicTools, name) { return .init(state: "music") }
        if anchored(lightTools, name) { return .init(beat: "lights") }
        if anchored(volumeTools, name) { return .init(beat: "yes") }
        return .init()
    }

    /// An assistant reply with the model's optional mood/gesture, minus what contradicts its class.
    public static func reply(_ text: String?, mood: String? = nil, gesture: String? = nil) -> BearReaction {
        let cls = classify(text)
        var out = classReaction[cls] ?? .init()
        let blocked = contradicts[cls] ?? []
        if let mood, moods.contains(mood), !blocked.contains(mood) { out.mood = mood }
        if out.beat == nil, let gesture, beats.contains(gesture), !blocked.contains(gesture) { out.beat = gesture }
        return out
    }

    /// `reaction {state, beat, mood}` for a conversation line (hub `entry_reaction`). `expression` is a bare mood or
    /// gesture name, as the line's model tag.
    public static func entry(_ text: String?, expression: String? = nil) -> BearReaction {
        let text = text ?? ""
        if text.drop(while: { $0.isWhitespace }).hasPrefix("→") {
            let t = parseTool(text)
            return tool(name: t.name, ok: t.ok)
        }
        let isBeat = expression.map { beats.contains($0) } ?? false
        return reply(text, mood: isBeat ? nil : expression, gesture: isBeat ? expression : nil)
    }
}
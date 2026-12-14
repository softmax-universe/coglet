/// Local JSON value used only by `PlanningPrompt`. Not a wire type, grant, or
/// cache-hit claim. Object keys are UTF-8 pairs so canonically equivalent Unicode
/// strings remain distinct (Swift `Dictionary` would collapse them).
public enum PlanningJSON: Sendable, Equatable {
    case null
    case bool(Bool)
    case integer(Int64)
    case string(String)
    case array([PlanningJSON])
    case object([(key: String, value: PlanningJSON)])

    public static func == (lhs: PlanningJSON, rhs: PlanningJSON) -> Bool {
        switch (lhs, rhs) {
        case (.null, .null): return true
        case (.bool(let a), .bool(let b)): return a == b
        case (.integer(let a), .integer(let b)): return a == b
        case (.string(let a), .string(let b)): return Array(a.utf8) == Array(b.utf8)
        case (.array(let a), .array(let b)): return a == b
        case (.object(let a), .object(let b)):
            guard a.count == b.count else { return false }
            for i in a.indices {
                if Array(a[i].key.utf8) != Array(b[i].key.utf8) { return false }
                if a[i].value != b[i].value { return false }
            }
            return true
        default: return false
        }
    }
}

/// Optional local helper that builds the gateway's existing two-string
/// `{system, user}` input shape (`coglet-llm` `request_body`: exactly those two
/// string keys). Not a provider client, grant, authority, or cache-hit claim,
/// and it adds no wire fields. Callers bound inputs and validate replies.
///
/// System JSON uses fixed field order: identity, instructions, ordered kit,
/// reply_schema. Kit order is preserved, never sorted. Nested object keys,
/// including Unicode keys, are sorted by UTF-8 bytes. User JSON is observations,
/// events, goals, program. Volatile tails must not change the system bytes.
public struct PlanningPrompt: Sendable, Equatable {
    public var identity: String
    public var instructions: String
    public var kit: [String]
    public var replySchema: PlanningJSON
    public var observations: PlanningJSON
    public var events: PlanningJSON
    public var goals: PlanningJSON
    public var program: PlanningJSON

    public init(
        identity: String,
        instructions: String,
        kit: [String],
        replySchema: PlanningJSON,
        observations: PlanningJSON,
        events: PlanningJSON,
        goals: PlanningJSON,
        program: PlanningJSON
    ) {
        self.identity = identity
        self.instructions = instructions
        self.kit = kit
        self.replySchema = replySchema
        self.observations = observations
        self.events = events
        self.goals = goals
        self.program = program
    }

    /// Exactly the two gateway strings. No clock, random ID, or ambient state.
    public func build() -> (system: String, user: String) {
        (system: encodeStable(), user: encodeTail())
    }

    /// Two-key map matching `request_body`'s `{system, user}` string input.
    public func gatewayInput() -> [String: String] {
        let built = build()
        return ["system": built.system, "user": built.user]
    }

    private func encodeStable() -> String {
        var out: [UInt8] = Array("{\"identity\":".utf8)
        appendJSONString(identity, into: &out)
        out.append(contentsOf: Array(",\"instructions\":".utf8))
        appendJSONString(instructions, into: &out)
        out.append(contentsOf: Array(",\"kit\":[".utf8))
        for (i, verb) in kit.enumerated() {
            if i > 0 { out.append(0x2C) }
            appendJSONString(verb, into: &out)
        }
        out.append(contentsOf: Array("],\"reply_schema\":".utf8))
        appendJSON(replySchema, into: &out)
        out.append(0x7D)
        return String(bytes: out, encoding: .utf8)!
    }

    private func encodeTail() -> String {
        var out: [UInt8] = Array("{\"observations\":".utf8)
        appendJSON(observations, into: &out)
        out.append(contentsOf: Array(",\"events\":".utf8))
        appendJSON(events, into: &out)
        out.append(contentsOf: Array(",\"goals\":".utf8))
        appendJSON(goals, into: &out)
        out.append(contentsOf: Array(",\"program\":".utf8))
        appendJSON(program, into: &out)
        out.append(0x7D)
        return String(bytes: out, encoding: .utf8)!
    }
}

private let hexDigits: [UInt8] = Array("0123456789abcdef".utf8)

private func appendJSON(_ value: PlanningJSON, into out: inout [UInt8]) {
    switch value {
    case .null:
        out.append(contentsOf: Array("null".utf8))
    case .bool(let v):
        out.append(contentsOf: Array((v ? "true" : "false").utf8))
    case .integer(let n):
        out.append(contentsOf: Array(String(n).utf8))
    case .string(let s):
        appendJSONString(s, into: &out)
    case .array(let items):
        out.append(0x5B)
        for (i, item) in items.enumerated() {
            if i > 0 { out.append(0x2C) }
            appendJSON(item, into: &out)
        }
        out.append(0x5D)
    case .object(let pairs):
        var sorted = pairs
        sorted.sort { $0.key.utf8.lexicographicallyPrecedes($1.key.utf8) }
        out.append(0x7B)
        for (i, pair) in sorted.enumerated() {
            if i > 0 { out.append(0x2C) }
            appendJSONString(pair.key, into: &out)
            out.append(0x3A)
            appendJSON(pair.value, into: &out)
        }
        out.append(0x7D)
    }
}

private func appendJSONString(_ s: String, into out: inout [UInt8]) {
    out.append(0x22)
    for c in s.utf8 {
        switch c {
        case 0x22, 0x5C:
            out.append(0x5C)
            out.append(c)
        case 0x08:
            out.append(contentsOf: [0x5C, 0x62])
        case 0x0C:
            out.append(contentsOf: [0x5C, 0x66])
        case 0x0A:
            out.append(contentsOf: [0x5C, 0x6E])
        case 0x0D:
            out.append(contentsOf: [0x5C, 0x72])
        case 0x09:
            out.append(contentsOf: [0x5C, 0x74])
        default:
            if c < 0x20 {
                out.append(contentsOf: [0x5C, 0x75, 0x30, 0x30, hexDigits[Int(c >> 4)], hexDigits[Int(c & 0x0F)]])
            } else {
                out.append(c)
            }
        }
    }
    out.append(0x22)
}

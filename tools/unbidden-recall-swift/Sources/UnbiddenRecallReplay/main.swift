import Foundation
import CogletSurface

struct Refusal: Error { let message: String }
func require(_ condition: Bool, _ message: String) throws {
    if !condition { throw Refusal(message: message) }
}

// Parse before Codable: Foundation decoders accept duplicate/unknown keys and
// some numeric coercions. This local recording profile accepts unsigned decimal
// integers only, with exact UInt64 range checks (never Double/NSNumber).
indirect enum Value {
    case object([String: Value]), array([Value]), string(String), number(UInt64), bool(Bool)
}
struct Parser {
    let bytes: [UInt8]
    var i = 0
    mutating func space() {
        while i < bytes.count && [9, 10, 13, 32].contains(bytes[i]) { i += 1 }
    }
    mutating func take(_ byte: UInt8) -> Bool {
        space()
        if i < bytes.count && bytes[i] == byte { i += 1; return true }
        return false
    }
    mutating func string() throws -> String {
        space()
        try require(i < bytes.count && bytes[i] == 34, "expected string")
        let start = i
        i += 1
        while i < bytes.count {
            let b = bytes[i]
            i += 1
            if b == 34 {
                let data = Data(bytes[start..<i])
                guard let result = try? JSONDecoder().decode(String.self, from: data) else {
                    throw Refusal(message: "invalid JSON string")
                }
                return result
            }
            if b == 92 {
                try require(i < bytes.count, "unfinished escape")
                i += 1
            }
        }
        throw Refusal(message: "unfinished string")
    }
    mutating func value(_ depth: Int = 0) throws -> Value {
        try require(depth <= 12, "depth exceeds 12")
        space()
        try require(i < bytes.count, "missing value")
        if take(123) {
            var result: [String: Value] = [:]
            if take(125) { return .object(result) }
            repeat {
                let key = try string()
                try require(result[key] == nil, "duplicate key")
                try require(take(58), "expected colon")
                result[key] = try value(depth + 1)
                if take(125) { return .object(result) }
                try require(take(44), "expected comma")
            } while true
        }
        if take(91) {
            var result: [Value] = []
            if take(93) { return .array(result) }
            repeat {
                try require(result.count < 2048, "array exceeds 2048")
                result.append(try value(depth + 1))
                if take(93) { return .array(result) }
                try require(take(44), "expected comma")
            } while true
        }
        if bytes[i] == 34 { return .string(try string()) }
        for (literal, result) in [("true", true), ("false", false)] {
            let token = Array(literal.utf8)
            if bytes[i...].starts(with: token) { i += token.count; return .bool(result) }
        }
        let start = i
        while i < bytes.count && (48...57).contains(bytes[i]) { i += 1 }
        try require(i > start, "expected unsigned integer, object, array, string or bool")
        try require(i - start == 1 || bytes[start] != 48, "leading zero")
        guard let number = UInt64(String(decoding: bytes[start..<i], as: UTF8.self)) else {
            throw Refusal(message: "integer overflow")
        }
        return .number(number)
    }
}

struct Fields {
    let fields: [String: Value]
    init(_ value: Value, _ names: [String]) throws {
        guard case .object(let object) = value else { throw Refusal(message: "expected object") }
        try require(Set(object.keys) == Set(names), "missing or unknown fields")
        fields = object
    }
    func string(_ key: String) throws -> String {
        guard case .string(let x) = fields[key] else { throw Refusal(message: "expected string: \(key)") }
        return x
    }
    func uint(_ key: String) throws -> UInt64 {
        guard case .number(let x) = fields[key] else { throw Refusal(message: "expected integer: \(key)") }
        return x
    }
    func uint32(_ key: String) throws -> UInt32 {
        guard let x = UInt32(exactly: try uint(key)) else { throw Refusal(message: "UInt32 overflow") }
        return x
    }
    func bool(_ key: String) throws -> Bool {
        guard case .bool(let x) = fields[key] else { throw Refusal(message: "expected bool: \(key)") }
        return x
    }
    func array(_ key: String, max: Int = 2048) throws -> [Value] {
        guard case .array(let x) = fields[key] else { throw Refusal(message: "expected array: \(key)") }
        try require(x.count <= max, "array limit: \(key)")
        return x
    }
    func strings(_ key: String, max: Int = 2048) throws -> [String] {
        try array(key, max: max).map {
            guard case .string(let x) = $0 else { throw Refusal(message: "expected string array") }
            return x
        }
    }
}

struct Record: Encodable {
    let id: String
    let text: String
    let tags: [String]
    let lastUsedMS: UInt64
    let stabilityMS: UInt64
    let weightPermille: UInt32
    let pinned: Bool
    init(_ r: RecallRecord) {
        id = r.id; text = r.text; tags = r.tags; lastUsedMS = r.lastUsedMS
        stabilityMS = r.stabilityMS; weightPermille = r.weightPermille; pinned = r.pinned
    }
}
struct Stamp: Encodable {
    let id: String
    let lastUnbiddenMS: UInt64
}
struct State: Encodable {
    let clockMS: UInt64
    let stamps: [Stamp]
    init(_ s: UnbiddenRecallState) {
        clockMS = s.clockMS
        stamps = s.stamps.map { Stamp(id: $0.id, lastUnbiddenMS: $0.lastUnbiddenMS) }
    }
}
struct Hit: Encodable {
    let record: Record
    let score: UInt64
    let chancePPM: UInt64
}
struct Preview: Encodable {
    let operationIndex: Int
    let hits: [Hit]
    let proposedState: State
}
struct Output: Encodable {
    let version = 1
    let state: State
    let previews: [Preview]
}

func replay(_ root: Value) throws -> Output {
    let input = try Fields(root, ["version", "records", "state", "operations"])
    try require(try input.uint("version") == 1, "version")
    let records = try input.array("records").map { value in
        let r = try Fields(value, ["id", "text", "tags", "lastUsedMS", "stabilityMS", "weightPermille", "pinned"])
        return try RecallRecord(id: r.string("id"), text: r.string("text"),
            tags: r.strings("tags", max: 8), lastUsedMS: r.uint("lastUsedMS"),
            stabilityMS: r.uint("stabilityMS"), weightPermille: r.uint32("weightPermille"), pinned: r.bool("pinned"))
    }
    let s = try Fields(input.fields["state"]!, ["clockMS", "stamps"])
    let stamps = try s.array("stamps").map { value in
        let f = try Fields(value, ["id", "lastUnbiddenMS"])
        return try UnbiddenRecallStamp(id: f.string("id"), lastUnbiddenMS: f.uint("lastUnbiddenMS"))
    }
    var state = UnbiddenRecallState(clockMS: try s.uint("clockMS"), stamps: stamps)
    // Validate even a recording with no operations. Do not retain these results.
    _ = try RecallSelection.select(records, query: RecallQuery(text: "", nowMS: UInt64.max, seed: 0, limit: 0))
    _ = try UnbiddenRecall.select([], perception: RecallQuery(text: "", nowMS: state.clockMS, seed: 0, limit: 1),
                                  state: state, cooldownMS: 0)
    var pending: UnbiddenRecallProposal?
    var previews: [Preview] = []
    for (index, value) in try input.array("operations", max: 16).enumerated() {
        guard case .object(let raw) = value, case .string(let op) = raw["op"] else {
            throw Refusal(message: "operation")
        }
        switch op {
        case "preview":
            let f = try Fields(value, ["op", "perception", "cooldownMS"])
            let q = try Fields(f.fields["perception"]!, ["text", "tags", "nowMS", "seed", "forgetfulnessPermille"])
            // No separate cursor: an uncommitted preview never advances retained time.
            let proposal = try UnbiddenRecall.select(records, perception: RecallQuery(
                text: q.string("text"), tags: q.strings("tags", max: 8), nowMS: q.uint("nowMS"),
                seed: q.uint("seed"), limit: 1, forgetfulnessPermille: q.uint32("forgetfulnessPermille")),
                state: state, cooldownMS: f.uint("cooldownMS"))
            pending = proposal
            previews.append(Preview(operationIndex: index, hits: proposal.hit.map {
                [Hit(record: Record($0.record), score: $0.score, chancePPM: $0.chancePPM)]
            } ?? [], proposedState: State(proposal.nextState)))
        case "commit":
            _ = try Fields(value, ["op"])
            guard let proposal = pending else { throw Refusal(message: "no proposal") }
            state = proposal.nextState
            pending = nil
        default: throw Refusal(message: "operation")
        }
    }
    return Output(state: State(state), previews: previews)
}

do {
    try require(CommandLine.arguments.count == 1, "arguments")
    let maximumBytes = 8 * 1024 * 1024
    var data = Data()
    while data.count <= maximumBytes {
        let chunk = try FileHandle.standardInput.read(upToCount: min(65536, maximumBytes + 1 - data.count)) ?? Data()
        if chunk.isEmpty { break }
        data.append(chunk)
    }
    try require(data.count <= maximumBytes, "input bytes")
    try require(String(data: data, encoding: .utf8) != nil, "UTF-8")
    var parser = Parser(bytes: Array(data))
    let root = try parser.value()
    parser.space()
    try require(parser.i == parser.bytes.count, "trailing input")
    let result = try replay(root)
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
    var output = try encoder.encode(result)
    output.append(10)
    try require(output.count <= 4 * 1024 * 1024, "output bytes")
    try FileHandle.standardOutput.write(contentsOf: output)
} catch {
    // Fixed, payload-free diagnostics for every refusal; stdout is not touched
    // until the entire recording and bounded result have succeeded.
    try? FileHandle.standardError.write(contentsOf: Data("UnbiddenRecallReplay: refused\n".utf8))
    exit(1)
}

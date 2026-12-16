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
    func kind() throws -> RecallMemoryKind {
        guard let kind = RecallMemoryKind(rawValue: try string("kind")) else {
            throw Refusal(message: "unknown memory kind")
        }
        return kind
    }
}

struct Hit: Encodable {
    let id: String
    let score: UInt64
    let chancePPM: UInt64
}
struct Selection: Encodable {
    let operationIndex: Int
    let hits: [Hit]
}
struct Output: Encodable {
    let batch: RecallReinforcementBatch
    let selections: [Selection]
}

func replay(_ root: Value) throws -> Output {
    let input = try Fields(root, ["version", "batch", "operations"])
    try require(try input.uint("version") == 1, "unsupported version")
    let state = try Fields(input.fields["batch"]!, ["records", "logicalTimeMS"])
    let records = try state.array("records").map { value in
        let r = try Fields(value, ["id", "text", "tags", "kind", "weightPermille", "pinned",
                                   "createdMS", "lastUsedMS", "stabilityMS", "uses"])
        return try ReinforcedRecallRecord(
            id: r.string("id"), text: r.string("text"), tags: r.strings("tags", max: 8),
            kind: r.kind(), weightPermille: r.uint32("weightPermille"), pinned: r.bool("pinned"),
            createdMS: r.uint("createdMS"), lastUsedMS: r.uint("lastUsedMS"),
            stabilityMS: r.uint("stabilityMS"), uses: r.uint("uses"))
    }
    var batch = RecallReinforcementBatch(records: records, logicalTimeMS: try state.uint("logicalTimeMS"))
    // SDK validation without retaining the empty-touch result. Even an empty
    // recording must reject malformed/duplicate/future state.
    _ = try RecallReinforcement.touch(batch, ids: [], nowMS: batch.logicalTimeMS)
    var cursor = batch.logicalTimeMS
    var selected: Set<[UInt8]> = []
    var hasSelection = false
    var selections: [Selection] = []
    for (index, value) in try input.array("operations", max: 256).enumerated() {
        guard case .object(let raw) = value, case .string(let op) = raw["op"] else {
            throw Refusal(message: "missing operation")
        }
        let names: [String]
        switch op {
        case "initialize": names = ["op", "nowMS", "id", "text", "tags", "kind", "weightPermille", "pinned"]
        case "select": names = ["op", "nowMS", "text", "tags", "seed", "limit", "forgetfulnessPermille"]
        case "touch": names = ["op", "nowMS", "ids", "forgetfulnessPermille"]
        default: throw Refusal(message: "unknown operation")
        }
        let f = try Fields(value, names)
        let now = try f.uint("nowMS")
        try require(now >= cursor, "operation clock regressed")
        cursor = now
        switch op {
        case "initialize":
            batch = try RecallReinforcement.initialize(batch, id: f.string("id"), text: f.string("text"),
                tags: f.strings("tags", max: 8), kind: f.kind(), weightPermille: f.uint32("weightPermille"),
                pinned: f.bool("pinned"), nowMS: now)
            hasSelection = false
            selected = []
        case "select":
            let limit = try f.uint("limit")
            try require(limit <= UInt64(RecallSelection.maximumHits), "hit limit")
            let hits = try RecallSelection.select(batch.records.map(\.selectionRecord), query: RecallQuery(
                text: f.string("text"), tags: f.strings("tags", max: 8), nowMS: now,
                seed: f.uint("seed"), limit: Int(limit), forgetfulnessPermille: f.uint32("forgetfulnessPermille")))
            selected = Set(hits.map { Array($0.record.id.utf8) })
            hasSelection = true
            selections.append(Selection(operationIndex: index, hits: hits.map {
                Hit(id: $0.record.id, score: $0.score, chancePPM: $0.chancePPM)
            }))
        default:
            let ids = try f.strings("ids")
            try require(hasSelection, "touch requires preceding selection")
            try require(ids.allSatisfy { selected.contains(Array($0.utf8)) }, "touch ID not selected")
            batch = try RecallReinforcement.touch(batch, ids: ids, nowMS: now,
                                                 forgetfulnessPermille: f.uint32("forgetfulnessPermille"))
            // One explicit choice per selection; replay of already committed
            // transactions is the caller's responsibility, not implicit dedup.
            hasSelection = false
            selected = []
        }
    }
    return Output(batch: batch, selections: selections)
}

do {
    try require(CommandLine.arguments.count == 1, "usage: RecallReplay < recording.json")
    let maximumBytes = 8 * 1024 * 1024
    var data = Data()
    while data.count <= maximumBytes {
        let chunk = try FileHandle.standardInput.read(upToCount: min(65536, maximumBytes + 1 - data.count)) ?? Data()
        if chunk.isEmpty { break }
        data.append(chunk)
    }
    try require(data.count <= maximumBytes, "input exceeds 8 MiB")
    var parser = Parser(bytes: Array(data))
    let root = try parser.value()
    parser.space()
    try require(parser.i == parser.bytes.count, "trailing input")
    let result = try replay(root)
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
    var output = try encoder.encode(result)
    output.append(10)
    try FileHandle.standardOutput.write(contentsOf: output)
} catch {
    // No caller text/state echoed, no stdout, no partial batch on refusal.
    let message = (error as? Refusal)?.message ?? "SDK or encoding refusal"
    try? FileHandle.standardError.write(contentsOf: Data("RecallReplay: \(message)\n".utf8))
    exit(1)
}

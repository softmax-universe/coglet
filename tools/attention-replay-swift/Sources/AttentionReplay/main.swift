import Foundation
import CogletSurface

// Deliberately narrower than general JSON: no floats, signed numbers or nulls.
// Parse keys before building dictionaries so duplicate (including escaped) keys
// cannot disappear in Foundation's keyed decoder. Every allocation is input-bound.
private enum Refusal: Error { case input, output }
private indirect enum Value {
    case object([String: Value]), array([Value]), string(String), uint(UInt64), bool(Bool)
    func fields(_ keys: Set<String>) throws -> [String: Value] {
        guard case let .object(o) = self, Set(o.keys) == keys else { throw Refusal.input }
        return o
    }
    var uint: UInt64 { get throws {
        guard case let .uint(n) = self else { throw Refusal.input }; return n
    } }
    var string: String { get throws {
        guard case let .string(s) = self else { throw Refusal.input }; return s
    } }
    var bool: Bool { get throws {
        guard case let .bool(b) = self else { throw Refusal.input }; return b
    } }
}
private struct Parser {
    let bytes: [UInt8]
    var i = 0
    var nodes = 0
    mutating func space() {
        while i < bytes.count && [9, 10, 13, 32].contains(bytes[i]) { i += 1 }
    }
    mutating func take(_ b: UInt8) throws {
        space()
        guard i < bytes.count, bytes[i] == b else { throw Refusal.input }
        i += 1
    }
    mutating func string() throws -> String {
        space()
        let start = i
        try take(34)
        while i < bytes.count {
            let b = bytes[i]; i += 1
            if b == 34 {
                return try JSONDecoder().decode(String.self, from: Data(bytes[start..<i]))
            }
            if b == 92 {
                guard i < bytes.count else { throw Refusal.input }
                i += 1 // JSONDecoder validates escapes and surrogate pairs below.
            }
        }
        throw Refusal.input
    }
    mutating func value(_ depth: Int = 0) throws -> Value {
        nodes += 1
        guard depth <= 8, nodes <= 250_000 else { throw Refusal.input }
        space()
        guard i < bytes.count else { throw Refusal.input }
        switch bytes[i] {
        case 123:
            i += 1; space()
            var o: [String: Value] = [:]
            if i < bytes.count, bytes[i] == 125 { i += 1; return .object(o) }
            while true {
                let key = try string()
                guard o[key] == nil else { throw Refusal.input }
                try take(58)
                o[key] = try value(depth + 1)
                space()
                if i < bytes.count, bytes[i] == 125 { i += 1; return .object(o) }
                try take(44)
            }
        case 91:
            i += 1; space()
            var a: [Value] = []
            if i < bytes.count, bytes[i] == 93 { i += 1; return .array(a) }
            while true {
                guard a.count < 20_000 else { throw Refusal.input }
                a.append(try value(depth + 1))
                space()
                if i < bytes.count, bytes[i] == 93 { i += 1; return .array(a) }
                try take(44)
            }
        case 34: return .string(try string())
        case 116, 102:
            let yes = bytes[i] == 116
            let literal = Array((yes ? "true" : "false").utf8)
            guard i + literal.count <= bytes.count,
                  Array(bytes[i..<(i + literal.count)]) == literal else { throw Refusal.input }
            i += literal.count
            return .bool(yes)
        case 48...57:
            let start = i
            while i < bytes.count, (48...57).contains(bytes[i]) { i += 1 }
            guard i - start == 1 || bytes[start] != 48,
                  let n = UInt64(String(decoding: bytes[start..<i], as: UTF8.self))
            else { throw Refusal.input }
            return .uint(n)
        default: throw Refusal.input
        }
    }
    mutating func document() throws -> Value {
        guard String(bytes: bytes, encoding: .utf8) != nil else { throw Refusal.input }
        let v = try value(); space()
        guard i == bytes.count else { throw Refusal.input }
        return v
    }
}
private typealias A = AttentionContext
private func fragment(_ v: Value) throws -> A.Fragment {
    let f = try v.fields(["text", "tokens"])
    return try A.Fragment(f["text"]!.string, tokens: f["tokens"]!.uint)
}
private func operation(_ v: Value) throws -> (UInt64, A.Input) {
    guard case let .object(o) = v, let kind = o["op"] else { throw Refusal.input }
    let name = try kind.string
    let keys: Set<String>
    switch name {
    case "event": keys = ["at", "op", "fragment", "completed"]
    case "begin", "prompt": keys = ["at", "op"]
    case "note": keys = ["at", "op", "generation", "fragment"]
    case "acknowledge": keys = ["at", "op", "evictedGeneration", "replacementGeneration"]
    default: throw Refusal.input
    }
    let f = try v.fields(keys)
    let at = try f["at"]!.uint
    let input: A.Input
    switch name {
    case "event": input = try .event(fragment(f["fragment"]!), completed: f["completed"]!.bool)
    case "begin": input = .begin
    case "prompt": input = .prompt
    case "note": input = try .note(generation: f["generation"]!.uint, fragment: fragment(f["fragment"]!))
    default: input = try .acknowledge(evictedGeneration: f["evictedGeneration"]!.uint,
                                     replacementGeneration: f["replacementGeneration"]!.uint)
    }
    return (at, input)
}
private struct Prompt: Encodable {
    let text: String
    let tokens: UInt64
    init(_ p: A.Prompt) { text = p.text; tokens = p.tokens }
}
private struct Note: Encodable {
    let generation: UInt64
    let first: UInt64
    let through: UInt64
    let fragment: A.Fragment
    init(_ n: A.Note) {
        generation = n.generation; first = n.first; through = n.through; fragment = n.fragment
    }
}
private struct Eviction: Encodable {
    let oldest: Note
    let replacement: Note
    init(_ e: A.Eviction) { oldest = Note(e.oldest); replacement = Note(e.replacement) }
}
private struct Record: Encodable {
    let index: Int
    let at: UInt64
    let kind: String
    var sequence: UInt64?
    var generation: UInt64?
    var first: UInt64?
    var through: UInt64?
    var prompt: Prompt?
    var eviction: Eviction?
    var recentSequences: [UInt64]?
    var notes: [Note]?
}
private func replay(_ data: Data) throws -> Data {
    var parser = Parser(bytes: Array(data))
    let root = try parser.document().fields(["limits", "system", "presence", "operations"])
    let l = try root["limits"]!.fields(["recentMicroseconds", "recentBytes", "recentTokens",
                                       "recentMax", "notesMax", "noteBytes", "noteTokens"])
    func integer(_ key: String) throws -> Int {
        guard let n = Int(exactly: try l[key]!.uint) else { throw Refusal.input }; return n
    }
    let limits = try A.Limits(recentMicroseconds: l["recentMicroseconds"]!.uint,
                             recentBytes: integer("recentBytes"), recentTokens: l["recentTokens"]!.uint,
                             recentMax: integer("recentMax"), notesMax: integer("notesMax"),
                             noteBytes: integer("noteBytes"), noteTokens: l["noteTokens"]!.uint)
    var context = try A(limits: limits, system: fragment(root["system"]!), presence: fragment(root["presence"]!))
    guard case let .array(operations) = root["operations"]! else { throw Refusal.input }
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
    var output = Data()
    func append(_ row: Record) throws {
        let line = try encoder.encode(row)
        guard output.count + line.count + 1 <= 16 * 1024 * 1024 else { throw Refusal.output }
        output.append(line); output.append(10)
    }
    for (index, v) in operations.enumerated() {
        let (at, input) = try operation(v)
        let result = try context.apply(at: at, input)
        var row = Record(index: index, at: at, kind: "")
        switch result {
        case let .event(sequence):
            row = Record(index: index, at: at, kind: "event", sequence: sequence)
        case let .summarize(s):
            row = Record(index: index, at: at, kind: "summarize", generation: s.generation,
                         first: s.first, through: s.through, prompt: Prompt(s.prompt))
        case let .noted(generation):
            row = Record(index: index, at: at, kind: "noted", generation: generation)
        case let .awaitingAcknowledgment(e):
            row = Record(index: index, at: at, kind: "awaitingAcknowledgment", eviction: Eviction(e))
        case let .prompt(p):
            row = Record(index: index, at: at, kind: "prompt", prompt: Prompt(p),
                         eviction: context.eviction.map(Eviction.init),
                         recentSequences: context.recentSequences, notes: context.notes.map(Note.init))
        }
        try append(row)
    }
    try append(Record(index: operations.count, at: context.now, kind: "final", prompt: Prompt(context.prompt),
                      eviction: context.eviction.map(Eviction.init),
                      recentSequences: context.recentSequences, notes: context.notes.map(Note.init)))
    return output
}

// No output is published until the complete bounded input has parsed and replayed.
// Never print decoder/SDK errors: those may embed caller-private fragments.
do {
    guard CommandLine.arguments.count == 1 else { throw Refusal.input }
    var input = Data()
    let maximum = 4 * 1024 * 1024
    while let chunk = try FileHandle.standardInput.read(upToCount: min(65536, maximum + 1 - input.count)),
          !chunk.isEmpty {
        input.append(chunk)
        guard input.count <= maximum else { throw Refusal.input }
    }
    let output = try replay(input)
    FileHandle.standardOutput.write(output)
} catch {
    FileHandle.standardError.write(Data("attention-replay: refused\n".utf8))
    exit(1)
}

import Foundation
import CogletSurface

private enum Invalid: Error { case input }

// Integer-only JSON, preserving UTF-8 object identity and rejecting duplicate
// decoded keys BEFORE any dictionary can erase them. Bounds precede recursion.
private struct Parser {
    let bytes: [UInt8]
    var i = 0
    var nodes = 0
    mutating func space() {
        while i < bytes.count && [9, 10, 13, 32].contains(bytes[i]) { i += 1 }
    }
    mutating func take(_ b: UInt8) throws {
        space()
        guard i < bytes.count, bytes[i] == b else { throw Invalid.input }
        i += 1
    }
    mutating func text() throws -> String {
        space()
        let start = i
        try take(34)
        while i < bytes.count {
            let b = bytes[i]; i += 1
            if b == 34 {
                let s = try JSONDecoder().decode(String.self, from: Data(bytes[start..<i]))
                guard s.utf8.count <= 8192 else { throw Invalid.input }
                return s
            }
            if b == 92 {
                guard i < bytes.count else { throw Invalid.input }
                i += 1 // JSONDecoder validates escapes, controls and surrogate pairs.
            }
        }
        throw Invalid.input
    }
    mutating func value(_ depth: Int = 0) throws -> WatchValue {
        guard depth <= 20, nodes < 65_536 else { throw Invalid.input }
        nodes += 1; space()
        guard i < bytes.count else { throw Invalid.input }
        switch bytes[i] {
        case 123:
            i += 1; space()
            var fields: [WatchField] = []
            var keys = Set<Data>()
            if i < bytes.count, bytes[i] == 125 { i += 1; return .object(fields) }
            while true {
                guard fields.count < 1024 else { throw Invalid.input }
                let key = try text()
                guard keys.insert(Data(key.utf8)).inserted else { throw Invalid.input }
                try take(58)
                fields.append(WatchField(key, try value(depth + 1)))
                space()
                if i < bytes.count, bytes[i] == 125 { i += 1; return .object(fields) }
                try take(44)
            }
        case 91:
            i += 1; space()
            var items: [WatchValue] = []
            if i < bytes.count, bytes[i] == 93 { i += 1; return .array(items) }
            while true {
                guard items.count < 1024 else { throw Invalid.input }
                items.append(try value(depth + 1)); space()
                if i < bytes.count, bytes[i] == 93 { i += 1; return .array(items) }
                try take(44)
            }
        case 34: return .string(try text())
        case 110, 116, 102:
            let token = bytes[i] == 110 ? "null" : (bytes[i] == 116 ? "true" : "false")
            let raw = Array(token.utf8)
            guard bytes.count - i >= raw.count,
                  bytes[i..<(i + raw.count)].elementsEqual(raw) else { throw Invalid.input }
            i += raw.count
            return token == "null" ? .null : .bool(token == "true")
        case 45, 48...57:
            let start = i
            let negative = bytes[i] == 45
            if negative { i += 1 }
            let digits = i
            while i < bytes.count, (48...57).contains(bytes[i]) { i += 1 }
            guard i > digits, i - digits == 1 || bytes[digits] != 48 else { throw Invalid.input }
            let number = String(decoding: bytes[start..<i], as: UTF8.self)
            if negative {
                guard let n = Int64(number), number != "-0" else { throw Invalid.input }
                return .integer(n)
            }
            guard let n = UInt64(number) else { throw Invalid.input }
            return .unsigned(n)
        default: throw Invalid.input
        }
    }
    mutating func document() throws -> WatchValue {
        guard String(bytes: bytes, encoding: .utf8) != nil else { throw Invalid.input }
        let v = try value(); space()
        guard i == bytes.count else { throw Invalid.input }
        return v
    }
}

private extension WatchValue {
    func fields(_ expected: Set<String>) throws -> [String: WatchValue] {
        guard case let .object(fields) = self,
              Set(fields.map { $0.name }) == expected, fields.count == expected.count
        else { throw Invalid.input }
        return Dictionary(uniqueKeysWithValues: fields.map { ($0.name, $0.value) })
    }
    var text: String { get throws {
        guard case let .string(s) = self else { throw Invalid.input }; return s
    } }
    var uint: UInt64 { get throws {
        guard case let .unsigned(n) = self else { throw Invalid.input }; return n
    } }
    var array: [WatchValue] { get throws {
        guard case let .array(a) = self else { throw Invalid.input }; return a
    } }
}
private enum Operation {
    case newThink(String, UInt64), thinking(UInt64), tool(String, WatchValue)
    case recall([WatchValue]), reply(String)
}
private func operation(_ value: WatchValue) throws -> Operation {
    guard case let .object(fields) = value,
          let op = fields.first(where: { $0.name == "op" }) else { throw Invalid.input }
    switch try op.value.text {
    case "newThink":
        let f = try value.fields(["op", "id", "workLimit"])
        let id = try f["id"]!.text
        guard !id.isEmpty, id.utf8.count <= 64,
              id.utf8.allSatisfy({ (48...57).contains($0) || (65...90).contains($0)
                  || (97...122).contains($0) || [45, 95].contains($0) }) else { throw Invalid.input }
        return try .newThink(id, f["workLimit"]!.uint)
    case "thinking":
        let f = try value.fields(["op", "units"])
        return try .thinking(f["units"]!.uint)
    case "tool":
        let f = try value.fields(["op", "tool", "arguments"])
        return try .tool(f["tool"]!.text, f["arguments"]!)
    case "recall":
        let f = try value.fields(["op", "results"])
        return try .recall(f["results"]!.array)
    case "reply":
        let f = try value.fields(["op", "accumulated"])
        return try .reply(f["accumulated"]!.text)
    default: throw Invalid.input
    }
}
private struct Row: Encodable {
    let index: Int
    let decision: String
    let usedWork: UInt64
    let callCount: Int
    let stopped: Bool
}
private func replay(_ data: Data) throws -> Data {
    var parser = Parser(bytes: Array(data))
    let root = try parser.document().fields(["provenance", "operations"])
    guard try root["provenance"]!.text == "caller-export" else { throw Invalid.input }
    let operations = try root["operations"]!.array.map(operation)
    guard !operations.isEmpty else { throw Invalid.input }
    // Validate ALL structure and unique think IDs before evaluating anything.
    var ids = Set<String>()
    for (index, op) in operations.enumerated() {
        if case let .newThink(id, _) = op {
            guard ids.insert(id).inserted else { throw Invalid.input }
        } else if index == 0 { throw Invalid.input }
    }
    var gate = ThinkHygiene(workLimit: 0)
    var output = Data()
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
    func append(_ index: Int, _ decision: String) throws {
        output.append(try encoder.encode(Row(index: index, decision: decision,
            usedWork: gate.usedWork, callCount: gate.callCount, stopped: gate.stopped)))
        output.append(10)
    }
    for (index, op) in operations.enumerated() {
        var decision = "admitted"
        do {
            switch op {
            case let .newThink(_, limit): gate = ThinkHygiene(workLimit: limit); decision = "newThink"
            case let .thinking(units): try gate.chargeThinking(units)
            case let .tool(name, args): try gate.admitTool(name, arguments: args)
            case let .recall(results):
                switch try gate.recall(results) {
                case .foundNothing: decision = "foundNothing"
                case .found: decision = "found"
                }
            case let .reply(text): decision = try gate.checkReply(text) == .stop ? "stop" : "proceed"
            }
        } catch let refusal as ThinkRefusal {
            // Only fixed SDK enum labels, never error descriptions or caller text.
            switch refusal {
            case .duplicateTool: decision = "refused:duplicateTool"
            case .limit: decision = "refused:limit"
            case .invalidCall: decision = "refused:invalidCall"
            case .budget: decision = "refused:budget"
            case .stopped: decision = "refused:stopped"
            }
        }
        try append(index, decision)
    }
    try append(operations.count, "final")
    return output
}

// Bounded stdin only; buffer the complete report until parsing and replay succeed.
// SDK refusals are report data; malformed local records fail atomically and quietly.
do {
    guard CommandLine.arguments.count == 1 else { throw Invalid.input }
    let maximum = 1024 * 1024
    var input = Data()
    while let chunk = try FileHandle.standardInput.read(upToCount: min(65_536, maximum + 1 - input.count)),
          !chunk.isEmpty {
        input.append(chunk)
        guard input.count <= maximum else { throw Invalid.input }
    }
    FileHandle.standardOutput.write(try replay(input))
} catch {
    FileHandle.standardError.write(Data("think-hygiene-replay: refused\n".utf8))
    exit(1)
}

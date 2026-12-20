import Foundation
import CogletSurface

struct Refusal: Error { let reason: String }

// A deliberately narrow JSON parser: four named scalar fields, no recursive values.
// Unlike dictionary decoding it also refuses duplicate keys and numeric coercions.
struct ObservationParser {
    let bytes: [UInt8]
    var index = 0
    mutating func spaces() {
        while index < bytes.count && [9, 13, 32].contains(bytes[index]) { index += 1 }
    }
    mutating func take(_ byte: UInt8) throws {
        spaces()
        guard index < bytes.count, bytes[index] == byte else { throw Refusal(reason: "invalid JSON") }
        index += 1
    }
    mutating func hex() throws -> UInt32 {
        var value: UInt32 = 0
        for _ in 0..<4 {
            guard index < bytes.count else { throw Refusal(reason: "truncated escape") }
            let b = bytes[index]; index += 1
            let digit: UInt32
            switch b {
            case 48...57: digit = UInt32(b - 48)
            case 65...70: digit = UInt32(b - 55)
            case 97...102: digit = UInt32(b - 87)
            default: throw Refusal(reason: "invalid escape")
            }
            value = value * 16 + digit
        }
        return value
    }
    mutating func string() throws -> String {
        try take(34)
        var result: [UInt8] = []
        while index < bytes.count {
            let b = bytes[index]; index += 1
            if b == 34 {
                guard let text = String(bytes: result, encoding: .utf8) else {
                    throw Refusal(reason: "invalid UTF-8")
                }
                return text
            }
            guard b >= 32 else { throw Refusal(reason: "control in string") }
            if b != 92 { result.append(b); continue }
            guard index < bytes.count else { throw Refusal(reason: "truncated escape") }
            let escape = bytes[index]; index += 1
            switch escape {
            case 34, 47, 92: result.append(escape)
            case 98: result.append(8)
            case 102: result.append(12)
            case 110: result.append(10)
            case 114: result.append(13)
            case 116: result.append(9)
            case 117:
                var scalar = try hex()
                if (0xD800...0xDBFF).contains(scalar) {
                    guard index + 1 < bytes.count, bytes[index] == 92, bytes[index + 1] == 117 else {
                        throw Refusal(reason: "unpaired surrogate")
                    }
                    index += 2
                    let low = try hex()
                    guard (0xDC00...0xDFFF).contains(low) else { throw Refusal(reason: "unpaired surrogate") }
                    scalar = 0x10000 + (scalar - 0xD800) * 1024 + low - 0xDC00
                }
                guard let unicode = UnicodeScalar(scalar) else { throw Refusal(reason: "invalid scalar") }
                result.append(contentsOf: String(unicode).utf8)
            default: throw Refusal(reason: "invalid escape")
            }
        }
        throw Refusal(reason: "unterminated string")
    }
    mutating func sequence() throws -> UInt64 {
        spaces()
        let start = index
        var value: UInt64 = 0
        while index < bytes.count, (48...57).contains(bytes[index]) {
            let digit = UInt64(bytes[index] - 48)
            let (product, overflow1) = value.multipliedReportingOverflow(by: 10)
            let (sum, overflow2) = product.addingReportingOverflow(digit)
            guard !overflow1, !overflow2 else { throw Refusal(reason: "sequence overflow") }
            value = sum; index += 1
        }
        guard index > start, index == start + 1 || bytes[start] != 48 else {
            throw Refusal(reason: "invalid unsigned integer")
        }
        return value
    }
    mutating func parse() throws -> Observation {
        try take(123)
        var keys = Set<String>()
        var reader: String?, thing: String?, state: String?, time: UInt64?
        for field in 0..<4 {
            if field > 0 { try take(44) }
            let key = try string()
            guard keys.insert(key).inserted else { throw Refusal(reason: "duplicate field") }
            try take(58)
            switch key {
            case "reader": reader = try string()
            case "thing": thing = try string()
            case "sequence": time = try sequence()
            case "state":
                spaces()
                if index + 4 <= bytes.count, Array(bytes[index..<index + 4]) == Array("null".utf8) {
                    index += 4
                } else { state = try string() }
            default: throw Refusal(reason: "unknown field")
            }
        }
        try take(125); spaces()
        guard index == bytes.count, let reader, let thing, let time,
              keys == Set(["reader", "thing", "state", "sequence"]) else {
            throw Refusal(reason: "missing field or trailing content")
        }
        return Observation(reader: reader, thing: thing, state: state, sequence: time)
    }
}

struct Observation {
    let reader: String
    let thing: String
    let state: String?
    let sequence: UInt64
}

struct Change: Encodable {
    let reader: String
    let thing: String
    let was: String
    let now: String?
    let sequence: UInt64
    enum CodingKeys: String, CodingKey { case reader, thing, was, now, sequence }
    init(_ change: LastSeenChange) {
        reader = change.reader; thing = change.entity; was = change.was
        now = change.now; sequence = change.sequence
    }
    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(reader, forKey: .reader); try c.encode(thing, forKey: .thing)
        try c.encode(was, forKey: .was); try c.encode(sequence, forKey: .sequence)
        if let now { try c.encode(now, forKey: .now) } else { try c.encodeNil(forKey: .now) }
    }
}
struct Entry: Encodable {
    let reader: String
    let thing: String
    let state: String
}

enum Replay {
    static let maximumInputBytes = 1_048_576
    static let maximumLineBytes = 16_384
    static let maximumRecords = 8_192
    static let maximumOutputBytes = 1_048_576

    static func append(_ bytes: Data, to output: inout Data) throws {
        guard bytes.count <= maximumOutputBytes - output.count else { throw Refusal(reason: "output byte cap") }
        output.append(bytes)
    }

    // Reads at most cap+1 bytes, including from streams. Never maps an unbounded file.
    static func read(_ handle: FileHandle) throws -> Data {
        var data = Data()
        while true {
            let chunk = try handle.read(upToCount: min(8192, maximumInputBytes + 1 - data.count)) ?? Data()
            if chunk.isEmpty { return data }
            data.append(chunk)
            guard data.count <= maximumInputBytes else { throw Refusal(reason: "input byte cap") }
        }
    }
    static func run(_ data: Data) throws -> Data {
        guard data.count <= maximumInputBytes else { throw Refusal(reason: "input byte cap") }
        guard !data.isEmpty, data.last == 10 else { throw Refusal(reason: "recording must end with LF") }
        guard String(data: data, encoding: .utf8) != nil else { throw Refusal(reason: "invalid UTF-8") }
        var table = LastSeenTable()
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        var output = Data("{\"changes\":[".utf8)
        var hasChange = false
        var start = data.startIndex
        var count = 0
        // Per-line scanning keeps the line list and parse tree bounded.
        for end in data.indices where data[end] == 10 {
            count += 1
            guard count <= maximumRecords else { throw Refusal(reason: "record cap") }
            guard end - start <= maximumLineBytes else { throw Refusal(reason: "line byte cap") }
            var parser = ObservationParser(bytes: Array(data[start..<end]))
            let observation = try parser.parse()
            if let diff = try table.observe(reader: observation.reader, entity: observation.thing,
                                            state: observation.state, sequence: observation.sequence) {
                if hasChange { try append(Data(",".utf8), to: &output) }
                try append(encoder.encode(Change(diff)), to: &output)
                hasChange = true
            }
            start = end + 1
        }
        try append(Data("],\"entries\":[".utf8), to: &output)
        for (index, row) in table.entries.enumerated() {
            if index > 0 { try append(Data(",".utf8), to: &output) }
            try append(encoder.encode(Entry(reader: row.reader, thing: row.entity, state: row.state)), to: &output)
        }
        try append(Data("],\"lastSequence\":\(table.lastSequence!)}\n".utf8), to: &output)
        return output
    }
}

// Nothing is written to stdout until the complete recording and report validate.
do {
    guard CommandLine.arguments.count == 2 else { throw Refusal(reason: "usage: LastSeenReplay FILE") }
    let handle = try FileHandle(forReadingFrom: URL(fileURLWithPath: CommandLine.arguments[1]))
    defer { try? handle.close() }
    let output = try Replay.run(Replay.read(handle))
    try FileHandle.standardOutput.write(contentsOf: output)
} catch {
    // Fixed diagnostics: do not echo caller-owned values or product data.
    try? FileHandle.standardError.write(contentsOf: Data("last-seen replay refused input or output\n".utf8))
    exit(1)
}

import Foundation
import CogletSurface
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

private enum Invalid: Error { case input }

// A small bounded JSON boundary, not a Box implementation. Foundation's keyed
// decoders discard duplicate keys and accept exponent/decimal integer spellings.
private indirect enum Value {
    case object([String: Value]), array([Value]), string(String), integer(Int), null
}

private struct Parser {
    let bytes: [UInt8]
    var index = 0

    mutating func whitespace() {
        while index < bytes.count && [9, 10, 13, 32].contains(bytes[index]) { index += 1 }
    }

    mutating func take(_ byte: UInt8) -> Bool {
        whitespace()
        guard index < bytes.count, bytes[index] == byte else { return false }
        index += 1
        return true
    }

    mutating func string() throws -> String {
        whitespace()
        let start = index
        guard take(34) else { throw Invalid.input }
        while index < bytes.count {
            let byte = bytes[index]
            index += 1
            if byte == 34 {
                return try JSONDecoder().decode(String.self, from: Data(bytes[start..<index]))
            }
            if byte == 92 {
                guard index < bytes.count else { throw Invalid.input }
                index += 1
            } else if byte < 32 { throw Invalid.input }
        }
        throw Invalid.input
    }

    mutating func value(depth: Int = 0) throws -> Value {
        guard depth <= 6 else { throw Invalid.input }
        whitespace()
        guard index < bytes.count else { throw Invalid.input }
        if bytes[index] == 34 { return .string(try string()) }
        if take(123) {
            var fields: [String: Value] = [:]
            var keys = Set<Data>()
            if take(125) { return .object(fields) }
            repeat {
                let key = try string()
                guard keys.insert(Data(key.utf8)).inserted, fields[key] == nil,
                      take(58) else { throw Invalid.input }
                fields[key] = try value(depth: depth + 1)
                if take(125) { return .object(fields) }
            } while take(44)
            throw Invalid.input
        }
        if take(91) {
            var values: [Value] = []
            if take(93) { return .array(values) }
            repeat {
                values.append(try value(depth: depth + 1))
                if take(93) { return .array(values) }
            } while take(44)
            throw Invalid.input
        }
        if bytes[index...].starts(with: [110, 117, 108, 108]) {
            index += 4
            return .null
        }
        let start = index
        if bytes[index] == 45 { index += 1 }
        let digits = index
        while index < bytes.count && (48...57).contains(bytes[index]) { index += 1 }
        guard index > digits, index - digits <= 10,
              index - digits == 1 || bytes[digits] != 48,
              let number = Int(String(decoding: bytes[start..<index], as: UTF8.self)) else {
            throw Invalid.input
        }
        return .integer(number)
    }

    mutating func parse() throws -> Value {
        let result = try value()
        whitespace()
        guard index == bytes.count else { throw Invalid.input }
        return result
    }
}

private func object(_ value: Value, keys: Set<String>) throws -> [String: Value] {
    guard case .object(let fields) = value, Set(fields.keys) == keys else { throw Invalid.input }
    return fields
}
private func text(_ value: Value?) throws -> String {
    guard case .string(let string) = value else { throw Invalid.input }
    return string
}
private func integer(_ value: Value?) throws -> Int {
    guard case .integer(let number) = value else { throw Invalid.input }
    return number
}
private func edges(_ value: Value?) throws -> BoxEdges {
    guard case .array(let values) = value, values.count == 4 else { throw Invalid.input }
    return try BoxEdges(left: integer(values[0]), top: integer(values[1]),
                        right: integer(values[2]), bottom: integer(values[3]))
}
private func selected(_ edges: BoxEdges, confidence: Int, request: String,
                      question: String, context: BoxContext) throws -> ValidatedBox {
    let answer = BoxAnswer(edges: edges, confidenceMillionths: confidence,
                           requestID: request, questionID: question)
    guard case .selected(let box) = try BoxRouter(thresholdMillionths: 0)
        .route(.success(answer), context: context) else { throw Invalid.input }
    return box
}
private func coordinates(_ box: ValidatedBox) -> [Int] {
    [box.edges.left, box.edges.top, box.edges.right, box.edges.bottom]
}

private func export(_ data: Data) throws -> Data {
    guard !data.isEmpty, data.count <= 4 * 1024 * 1024,
          String(data: data, encoding: .utf8) != nil,
          !data.starts(with: [239, 187, 191]) else { throw Invalid.input }
    let bytes = [UInt8](data)
    let count = bytes.reduce(0) { $0 + ($1 == 10 ? 1 : 0) } + (bytes.last == 10 ? 0 : 1)
    guard count <= 10_000 else { throw Invalid.input }
    var lines = bytes.split(separator: 10, omittingEmptySubsequences: false)
    if bytes.last == 10 { lines.removeLast() }
    var ids = Set<Data>()
    var output = Data()
    for (offset, line) in lines.enumerated() {
        let delimiter = offset < lines.count - 1 || bytes.last == 10 ? 1 : 0
        guard !line.isEmpty, line.count + delimiter <= 16 * 1024 else { throw Invalid.input }
        var parser = Parser(bytes: Array(line))
        let row = try object(parser.parse(), keys: ["record_id", "width", "height", "ground_truth",
                                                  "expected_request_id", "expected_question_id", "answer"])
        let id = try text(row["record_id"])
        guard (1...128).contains(id.unicodeScalars.count),
              id.unicodeScalars.contains(where: { !CharacterSet.whitespacesAndNewlines.contains($0) }),
              !id.unicodeScalars.contains(where: { $0.value < 32 || $0.value == 127 }),
              ids.insert(Data(id.utf8)).inserted else { throw Invalid.input }
        let request = try text(row["expected_request_id"])
        let question = try text(row["expected_question_id"])
        let context = try BoxContext(width: integer(row["width"]), height: integer(row["height"]),
                                     coordinates: .topLeftHalfOpenIntegerPixels,
                                     requestID: request, questionID: question)
        let truth = try selected(edges(row["ground_truth"]), confidence: 0,
                                 request: request, question: question, context: context)
        let prediction: Any
        switch row["answer"] {
        case .null: prediction = NSNull()
        case .object(let answer):
            let status = try text(answer["status"])
            if status == "abstained" {
                _ = try object(.object(answer), keys: ["status"])
                prediction = ["status": "abstained"]
            } else {
                _ = try object(.object(answer), keys: ["status", "box", "confidence_millionths",
                                                        "request_id", "question_id"])
                guard status == "predicted" else { throw Invalid.input }
                let box = try selected(edges(answer["box"]), confidence: integer(answer["confidence_millionths"]),
                                       request: text(answer["request_id"]), question: text(answer["question_id"]),
                                       context: context)
                prediction = ["status": "predicted", "box": coordinates(box),
                              "confidence_millionths": box.confidence.millionths] as [String: Any]
            }
        default: throw Invalid.input
        }
        let normalized: [String: Any] = ["record_id": id, "width": context.width, "height": context.height,
                                         "ground_truth": coordinates(truth), "prediction": prediction]
        let encoded = try JSONSerialization.data(withJSONObject: normalized, options: [.sortedKeys])
        guard encoded.count + 1 <= 16 * 1024,
              output.count + encoded.count + 1 <= 4 * 1024 * 1024 else { throw Invalid.input }
        output.append(encoded)
        output.append(10)
    }
    return output
}

private func readInput(_ path: String) throws -> Data {
    // Nonblocking open followed by fstat refuses devices/FIFOs without waiting.
    let fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC)
    guard fd >= 0 else { throw Invalid.input }
    defer { close(fd) }
    var info = stat()
    guard fstat(fd, &info) == 0, (info.st_mode & mode_t(S_IFMT)) == mode_t(S_IFREG),
          info.st_size <= 4 * 1024 * 1024 else { throw Invalid.input }
    let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: false)
    var data = Data()
    let maximum = 4 * 1024 * 1024
    while data.count <= maximum {
        let chunk = try handle.read(upToCount: min(64 * 1024, maximum + 1 - data.count)) ?? Data()
        if chunk.isEmpty { return data }
        data.append(chunk)
    }
    throw Invalid.input
}

do {
    guard CommandLine.arguments.count == 2 else { throw Invalid.input }
    let output = try export(readInput(CommandLine.arguments[1]))
    try FileHandle.standardOutput.write(contentsOf: output)
} catch {
    // No paths, parser excerpts, record IDs or private payloads in diagnostics.
    try? FileHandle.standardError.write(contentsOf: Data("box-export: invalid input or output failure\n".utf8))
    exit(2)
}

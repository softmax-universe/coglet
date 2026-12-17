import Foundation
import CogletSurface
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

private enum Refusal: Error { case input }
private let maximumBytes = 4 * 1024 * 1024

// Transport validation only. Selection and all ranking semantics belong to the SDK.
private indirect enum Value {
    case object([String: Value]), array([Value]), string(String), number(String)
}

private struct Parser {
    let bytes: [UInt8]
    var index = 0
    var nodes = 0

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
        guard take(34) else { throw Refusal.input }
        while index < bytes.count {
            let byte = bytes[index]
            index += 1
            if byte == 34 {
                // Validates escapes and surrogate pairs, without repairing UTF-8.
                return try JSONDecoder().decode(String.self, from: Data(bytes[start..<index]))
            }
            if byte == 92 {
                guard index < bytes.count else { throw Refusal.input }
                index += 1
            } else if byte < 32 { throw Refusal.input }
        }
        throw Refusal.input
    }
    mutating func digits() -> Int {
        let start = index
        while index < bytes.count && (48...57).contains(bytes[index]) { index += 1 }
        return index - start
    }
    mutating func value(depth: Int = 0) throws -> Value {
        nodes += 1
        guard depth <= 6, nodes <= 262_144 else { throw Refusal.input }
        whitespace()
        guard index < bytes.count else { throw Refusal.input }
        if bytes[index] == 34 { return .string(try string()) }
        if take(123) {
            var fields: [String: Value] = [:]
            if take(125) { return .object(fields) }
            repeat {
                let key = try string()
                guard fields[key] == nil, take(58) else { throw Refusal.input }
                fields[key] = try value(depth: depth + 1)
                if take(125) { return .object(fields) }
            } while take(44)
            throw Refusal.input
        }
        if take(91) {
            var values: [Value] = []
            if take(93) { return .array(values) }
            repeat {
                values.append(try value(depth: depth + 1))
                if take(93) { return .array(values) }
            } while take(44)
            throw Refusal.input
        }
        let start = index
        if bytes[index] == 45 { index += 1 }
        let integerStart = index
        let count = digits()
        guard count > 0, count == 1 || bytes[integerStart] != 48 else { throw Refusal.input }
        if index < bytes.count && bytes[index] == 46 {
            index += 1
            guard digits() > 0 else { throw Refusal.input }
        }
        if index < bytes.count && [69, 101].contains(bytes[index]) {
            index += 1
            if index < bytes.count && [43, 45].contains(bytes[index]) { index += 1 }
            guard digits() > 0 else { throw Refusal.input }
        }
        guard index - start <= 64 else { throw Refusal.input }
        return .number(String(decoding: bytes[start..<index], as: UTF8.self))
    }
    mutating func parse() throws -> Value {
        let result = try value()
        whitespace()
        guard index == bytes.count else { throw Refusal.input }
        return result
    }
}

private func object(_ value: Value?, keys: Set<String>) throws -> [String: Value] {
    guard case .object(let fields) = value, Set(fields.keys) == keys else { throw Refusal.input }
    return fields
}
private func text(_ value: Value?) throws -> String {
    guard case .string(let result) = value else { throw Refusal.input }
    return result
}
private func number(_ value: Value?) throws -> Double {
    guard case .number(let token) = value, let result = Double(token), result.isFinite else {
        throw Refusal.input
    }
    return result
}
private func vector(_ value: Value?) throws -> [Double] {
    guard case .array(let values) = value,
          (1...EmbeddingRecall.maximumDimensions).contains(values.count) else { throw Refusal.input }
    return try values.map { try number($0) }
}
private func replay(_ data: Data) throws -> Data {
    guard !data.isEmpty, data.count <= maximumBytes,
          String(data: data, encoding: .utf8) != nil,
          !data.starts(with: [239, 187, 191]) else { throw Refusal.input }
    var parser = Parser(bytes: Array(data))
    let root = try object(parser.parse(), keys: ["provenance", "query", "records"])
    let provenance = try text(root["provenance"])
    guard (1...256).contains(provenance.utf8.count),
          provenance.unicodeScalars.contains(where: { !CharacterSet.whitespacesAndNewlines.contains($0) }),
          !provenance.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else {
        throw Refusal.input
    }
    let query = try object(root["query"], keys: ["vector", "baselineSimilarity", "embeddingWeight", "limit"])
    guard case .number(let limitToken) = query["limit"], let limit = Int(limitToken) else {
        throw Refusal.input
    }
    let recordedQuery = try EmbeddingRecallQuery(
        vector: vector(query["vector"]), baselineSimilarity: number(query["baselineSimilarity"]),
        embeddingWeight: number(query["embeddingWeight"]), limit: limit)
    guard case .array(let rows) = root["records"], rows.count <= EmbeddingRecall.maximumRecords else {
        throw Refusal.input
    }
    let records = try rows.map { row -> EmbeddingRecallRecord in
        let fields = try object(row, keys: ["id", "vector", "baseScore", "weight"])
        return try EmbeddingRecallRecord(id: text(fields["id"]), vector: vector(fields["vector"]),
                                         baseScore: number(fields["baseScore"]), weight: number(fields["weight"]))
    }
    let hits = try EmbeddingRecall.select(records, query: recordedQuery)
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
    var output = try encoder.encode(hits)
    output.append(10)
    return output
}

private func readInput(_ path: String) throws -> Data {
    // Refuse devices and FIFOs without waiting; recheck the byte budget while reading.
    let fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC)
    guard fd >= 0 else { throw Refusal.input }
    defer { close(fd) }
    var info = stat()
    guard fstat(fd, &info) == 0, (info.st_mode & mode_t(S_IFMT)) == mode_t(S_IFREG),
          info.st_size <= maximumBytes else { throw Refusal.input }
    let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: false)
    var data = Data()
    while data.count <= maximumBytes {
        let chunk = try handle.read(upToCount: min(64 * 1024, maximumBytes + 1 - data.count)) ?? Data()
        if chunk.isEmpty { return data }
        data.append(chunk)
    }
    throw Refusal.input
}

do {
    guard CommandLine.arguments.count == 2 else { throw Refusal.input }
    let output = try replay(readInput(CommandLine.arguments[1]))
    try FileHandle.standardOutput.write(contentsOf: output)
} catch {
    // No caller paths, IDs, vectors or parser excerpts in diagnostics.
    try? FileHandle.standardError.write(contentsOf: Data("embedding-recall: invalid input or output failure\n".utf8))
    exit(2)
}

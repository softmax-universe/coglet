import Foundation

/// Opt-in, caller-owned local facts only. No clock, persistence, provider or context wiring.
/// Digests detect accidental drift; they are not authentication or claims of authority.
public struct NarratorDiary: Equatable, Sendable {
    public static let maxEntries = 4096
    public static let maxFacts = 16
    public static let maxFactBytes = 256
    public static let maxIDBytes = 128
    public static let maxEntryBytes = 2048
    public static let recentEntries = 50
    // Conservative canonical JSON upper bound, including six-byte control escapes.
    public static let maxLineBytes = 16_384
    public static let maxJSONLBytes = maxEntries * maxLineBytes

    public enum Error: Swift.Error, Equatable {
        case invalid(String), limit(String), duplicateRun, notCanonical, mismatch(String)
    }
    public enum Outcome: Sendable { case completed, failed, cancelled }

    public struct RunCompletion: Sendable {
        public let runID: String
        public let coglet: String
        public let outcome: Outcome
        public let atMS: UInt64
        public let facts: [String]

        public init(runID: String, coglet: String, outcome: Outcome, atMS: UInt64, facts: [String]) {
            self.runID = runID
            self.coglet = coglet
            self.outcome = outcome
            self.atMS = atMS
            self.facts = facts
        }
    }

    public struct Entry: Equatable, Sendable {
        public let index: UInt64
        public let runID: String
        public let coglet: String
        public let atMS: UInt64
        public let text: String
        public let digest: String

        fileprivate var json: String {
            "{\"index\":\(index),\"run_id\":\(quote(runID)),\"coglet\":\(quote(coglet)),\"at_ms\":\(atMS),\"text\":\(quote(text)),\"digest\":\(quote(digest))}"
        }
    }

    /// A frozen range, not a live 'latest N' query. Store these bytes yourself if needed.
    public struct Injection: Equatable, Sendable {
        public let first: UInt64
        public let count: UInt64
        public let headDigest: String
        public let textDigest: String

        public init(first: UInt64, count: UInt64, headDigest: String, textDigest: String) {
            self.first = first
            self.count = count
            self.headDigest = headDigest
            self.textDigest = textDigest
        }

        public func encode() -> Data {
            Data("{\"first\":\(first),\"count\":\(count),\"head_digest\":\(quote(headDigest)),\"text_digest\":\(quote(textDigest))}".utf8)
        }

        public static func parse(_ data: Data) throws -> Self {
            guard data.count <= 256 else { throw Error.limit("injection bytes") }
            var reader = Reader(data)
            try reader.take("{\"first\":")
            let first = try reader.uint()
            try reader.take(",\"count\":")
            let count = try reader.uint()
            try reader.take(",\"head_digest\":")
            let head = try reader.string()
            try reader.take(",\"text_digest\":")
            let text = try reader.string()
            try reader.take("}")
            let result = Self(first: first, count: count, headDigest: head, textDigest: text)
            guard result.encode() == data else { throw Error.notCanonical }
            try result.validate()
            return result
        }

        fileprivate func validate() throws {
            guard (count != 0 || first == 0),
                  first <= UInt64(maxEntries), count <= UInt64(maxEntries),
                  first <= UInt64(maxEntries) - count else { throw Error.mismatch("diary range") }
            func digest(_ value: String) -> Bool {
                value.utf8.count == 16 && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
            }
            guard digest(textDigest), (count == 0 ? headDigest.isEmpty : digest(headDigest)) else {
                throw Error.mismatch("digest format")
            }
        }
    }

    public private(set) var entries: [Entry] = []
    public init() {}

    public static func narrate(_ run: RunCompletion) throws -> String {
        try ident(run.runID, "run_id")
        try ident(run.coglet, "coglet")
        guard run.facts.count <= maxFacts else { throw Error.limit("facts") }
        for fact in run.facts {
            guard !fact.isEmpty, !controls(fact) else { throw Error.invalid("fact") }
            guard fact.utf8.count <= maxFactBytes else { throw Error.limit("fact bytes") }
        }
        let verb: String
        switch run.outcome {
        case .completed: verb = "finished"
        case .failed: verb = "failed in"
        case .cancelled: verb = "was cancelled during"
        }
        let body = run.facts.isEmpty ? "nothing notable" : run.facts.joined(separator: "; ")
        let text = "I \(verb) run \(run.runID) in \(run.coglet): \(body)."
        guard text.utf8.count <= maxEntryBytes else { throw Error.limit("entry bytes") }
        return text
    }

    /// Validates everything before mutation. Equal times are allowed; IDs are byte-exact.
    @discardableResult
    public mutating func recordRun(_ run: RunCompletion) throws -> Entry {
        let text = try Self.narrate(run)
        let index = UInt64(entries.count)
        let digest = Self.entryDigest(previous: entries.last?.digest ?? "", index: index,
            runID: run.runID, coglet: run.coglet, atMS: run.atMS, text: text)
        let entry = Entry(index: index, runID: run.runID, coglet: run.coglet,
            atMS: run.atMS, text: text, digest: digest)
        try validateAppend(entry)
        entries.append(entry)
        return entry
    }

    private func validateAppend(_ entry: Entry) throws {
        guard entries.count < Self.maxEntries else { throw Error.limit("entries") }
        try Self.ident(entry.runID, "run_id")
        try Self.ident(entry.coglet, "coglet")
        guard !entry.text.isEmpty, entry.text.utf8.count <= Self.maxEntryBytes else {
            throw Error.limit("entry bytes")
        }
        guard !entries.contains(where: { $0.runID.utf8.elementsEqual(entry.runID.utf8) }) else {
            throw Error.duplicateRun
        }
        if let last = entries.last, entry.atMS < last.atMS { throw Error.invalid("time order") }
    }

    /// Newest n entries, oldest first; negative counts select nothing, large counts clamp to 50.
    public func recent(_ n: Int) -> [Entry] {
        Array(entries.suffix(min(max(n, 0), Self.recentEntries)))
    }

    public func encode() -> Data {
        Data(entries.map { $0.json + "\n" }.joined().utf8)
    }

    /// Strict canonical Rust-compatible JSONL, with bounded bytes/lines before decoding.
    /// Returns a new diary, so any refusal leaves the caller's existing value unchanged.
    public static func parse(_ data: Data) throws -> Self {
        guard data.count <= maxJSONLBytes else { throw Error.limit("jsonl bytes") }
        if data.isEmpty { return Self() }
        guard data.last == 10 else { throw Error.notCanonical }
        var diary = Self()
        var start = data.startIndex
        for end in data.indices where data[end] == 10 {
            guard diary.entries.count < maxEntries else { throw Error.limit("entries") }
            guard end - start <= maxLineBytes else { throw Error.limit("line bytes") }
            let line = Data(data[start..<end])
            var reader = Reader(line)
            try reader.take("{\"index\":")
            let index = try reader.uint()
            try reader.take(",\"run_id\":")
            let runID = try reader.string()
            try reader.take(",\"coglet\":")
            let coglet = try reader.string()
            try reader.take(",\"at_ms\":")
            let time = try reader.uint()
            try reader.take(",\"text\":")
            let text = try reader.string()
            try reader.take(",\"digest\":")
            let digest = try reader.string()
            try reader.take("}")
            let entry = Entry(index: index, runID: runID, coglet: coglet, atMS: time, text: text, digest: digest)
            guard Data(entry.json.utf8) == line else { throw Error.notCanonical }
            guard index == UInt64(diary.entries.count), digest == entryDigest(
                previous: diary.entries.last?.digest ?? "", index: index,
                runID: runID, coglet: coglet, atMS: time, text: text) else {
                throw Error.mismatch("diary chain")
            }
            try diary.validateAppend(entry)
            diary.entries.append(entry)
            start = end + 1
        }
        return diary
    }

    /// Explicit local selection only: does not inject into a model or acquire a transcript.
    public func injectRecent(_ n: Int) -> (injection: Injection, text: String) {
        let slice = recent(n)
        let text = Self.lines(slice)
        return (Injection(first: slice.first?.index ?? 0, count: UInt64(slice.count),
            headDigest: slice.last?.digest ?? "", textDigest: Self.fnv([Array(text.utf8)])), text)
    }

    /// Rebuild only the recorded range. Later appends cannot change this result.
    public func replay(_ injection: Injection) throws -> String {
        try injection.validate()
        guard injection.first + injection.count <= UInt64(entries.count) else {
            throw Error.mismatch("diary range")
        }
        let slice = Array(entries[Int(injection.first)..<Int(injection.first + injection.count)])
        guard (slice.last?.digest ?? "") == injection.headDigest else { throw Error.mismatch("head digest") }
        let text = Self.lines(slice)
        guard Self.fnv([Array(text.utf8)]) == injection.textDigest else { throw Error.mismatch("text digest") }
        return text
    }

    private static func lines(_ entries: [Entry]) -> String {
        entries.map { "- [#\($0.index) t=\($0.atMS)] \($0.text)\n" }.joined()
    }
    private static func controls(_ text: String) -> Bool {
        text.unicodeScalars.contains { $0.value <= 31 || (127...159).contains($0.value) }
    }
    private static func ident(_ value: String, _ name: String) throws {
        guard !value.isEmpty, value.utf8.count <= maxIDBytes, !controls(value) else { throw Error.invalid(name) }
    }
    private static func little(_ value: UInt64) -> [UInt8] {
        (0..<8).map { UInt8(truncatingIfNeeded: value >> ($0 * 8)) }
    }
    private static func fnv(_ parts: [[UInt8]]) -> String {
        var hash: UInt64 = 0xcbf29ce484222325
        for part in parts {
            for byte in little(UInt64(part.count)) + part {
                hash = (hash ^ UInt64(byte)) &* 0x100000001b3
            }
        }
        return String(repeating: "0", count: 16 - String(hash, radix: 16).count) + String(hash, radix: 16)
    }
    private static func entryDigest(previous: String, index: UInt64, runID: String,
                                    coglet: String, atMS: UInt64, text: String) -> String {
        fnv([Array(previous.utf8), little(index), Array(runID.utf8), Array(coglet.utf8), little(atMS), Array(text.utf8)])
    }
}

// serde_json's canonical string spelling, independent of Foundation key ordering/number coercion.
private func quote(_ text: String) -> String {
    var out = "\""
    for scalar in text.unicodeScalars {
        switch scalar.value {
        case 34: out += "\\\""
        case 92: out += "\\\\"
        case 8: out += "\\b"
        case 9: out += "\\t"
        case 10: out += "\\n"
        case 12: out += "\\f"
        case 13: out += "\\r"
        case 0...31: out += String(format: "\\u%04x", scalar.value)
        default: out.unicodeScalars.append(scalar)
        }
    }
    return out + "\""
}

private struct Reader {
    let bytes: [UInt8]
    var position = 0
    init(_ data: Data) { bytes = Array(data) }
    mutating func take(_ literal: String) throws {
        let expected = Array(literal.utf8)
        guard position + expected.count <= bytes.count,
              bytes[position..<position + expected.count].elementsEqual(expected) else {
            throw NarratorDiary.Error.notCanonical
        }
        position += expected.count
    }
    mutating func uint() throws -> UInt64 {
        let start = position
        var value: UInt64 = 0
        while position < bytes.count, (48...57).contains(bytes[position]) {
            let (product, a) = value.multipliedReportingOverflow(by: 10)
            let (sum, b) = product.addingReportingOverflow(UInt64(bytes[position] - 48))
            guard !a, !b else { throw NarratorDiary.Error.notCanonical }
            value = sum
            position += 1
        }
        guard position > start, position - start == 1 || bytes[start] != 48 else {
            throw NarratorDiary.Error.notCanonical
        }
        return value
    }
    mutating func string() throws -> String {
        let start = position
        try take("\"")
        var escaped = false
        while position < bytes.count {
            let byte = bytes[position]
            position += 1
            if !escaped && byte == 34 {
                let data = Data(bytes[start..<position])
                guard String(data: data, encoding: .utf8) != nil,
                      let value = try? JSONDecoder().decode(String.self, from: data) else {
                    throw NarratorDiary.Error.notCanonical
                }
                return value
            }
            if !escaped && byte == 92 { escaped = true } else { escaped = false }
        }
        throw NarratorDiary.Error.notCanonical
    }
}

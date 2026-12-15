import Foundation

extension ScoreRouter {
    /// Consume one named Score from the host's recorded `decide.ask` result JSON.
    /// This is offline value conversion, not a Session/provider call. The host has
    /// no request ID here: correlation, freshness, legality and grants remain the
    /// caller's responsibility. No input is changed and no fallback is executed.
    ///
    /// Bounds are checked before allocation/decoding: 1 MiB, four object levels,
    /// 67 objects, 20,000 values, 255 members/object and 1024 UTF-8 bytes/string.
    /// These cover all 32 host questions with 255-label distributions. Only the
    /// selected answer is interpreted; other answers never affect the ordinal.
    public func routeRecorded<Value>(
        _ result: Result<Data, any Swift.Error>,
        question: String,
        levels: OrderedScore<Value>
    ) -> ScoreRoute<Value> {
        switch result {
        case .failure: return .fallback(.backendError)
        case .success(let data):
            do {
                guard !question.isEmpty, question.utf8.count <= 1024,
                      data.count <= 1_048_576 else { throw RecordedScoreInvalid.json }
                var reader = RecordedScoreJSON(bytes: Array(data))
                let root = try reader.parse().object()
                try root.require(["answers", "usage"])
                let usage = try root.get("usage").object()
                try usage.require(["input_tokens", "cost_microunits"])
                _ = try usage.get("input_tokens").uint()
                _ = try usage.get("cost_microunits").uint()
                let answers = try root.get("answers").object()
                guard (1...32).contains(answers.count) else { throw RecordedScoreInvalid.json }
                let answer = try answers.get(question).object()
                try answer.require(["kind", "score", "probabilities", "confidence"])
                guard try answer.get("kind").text() == "score" else { throw RecordedScoreInvalid.json }
                let ordinal = try answer.get("score").uint()
                let confidence = try answer.get("confidence").uint()
                guard ordinal < UInt64(levels.levels.count), confidence <= 1_000_000 else {
                    throw RecordedScoreInvalid.json
                }
                let distribution = try answer.get("probabilities").object()
                guard distribution.count == levels.levels.count else { throw RecordedScoreInvalid.json }
                let probabilities = try distribution.map { entry -> ScoreProbabilityEntry in
                    let value = try entry.value.uint()
                    guard value <= 1_000_000 else { throw RecordedScoreInvalid.json }
                    return ScoreProbabilityEntry(label: entry.key, millionths: Int(value))
                }
                // The existing policy validates byte-exact coverage, total, ordinal,
                // and independent confidence before returning any caller-owned value.
                return route(.success(ScoreAnswer(ordinal: Int(ordinal), probabilities: probabilities,
                    confidenceMillionths: Int(confidence))), levels: levels)
            } catch {
                return .fallback(.malformedResult)
            }
        }
    }
}

private enum RecordedScoreInvalid: Swift.Error { case json }
private struct RecordedScoreMember {
    let key: String
    let value: RecordedScoreValue
}
private indirect enum RecordedScoreValue {
    case object([RecordedScoreMember]), text(String), unsigned(UInt64)

    func object() throws -> [RecordedScoreMember] {
        guard case .object(let members) = self else { throw RecordedScoreInvalid.json }
        return members
    }
    func text() throws -> String {
        guard case .text(let string) = self else { throw RecordedScoreInvalid.json }
        return string
    }
    func uint() throws -> UInt64 {
        guard case .unsigned(let number) = self else { throw RecordedScoreInvalid.json }
        return number
    }
}
private extension Array where Element == RecordedScoreMember {
    func get(_ key: String) throws -> RecordedScoreValue {
        guard let member = first(where: { $0.key.utf8.elementsEqual(key.utf8) }) else {
            throw RecordedScoreInvalid.json
        }
        return member.value
    }
    func require(_ keys: [String]) throws {
        guard count == keys.count else { throw RecordedScoreInvalid.json }
        for key in keys { _ = try get(key) }
    }
}

/// Isolated reader for the host result vocabulary (objects, strings, unsigned
/// integer tokens only). Never uses a String-keyed dictionary/JSONSerialization:
/// duplicate escaped keys and byte-distinct Unicode spellings must survive.
private struct RecordedScoreJSON {
    let bytes: [UInt8]
    private var position = 0
    private var objects = 0
    private var values = 0

    init(bytes: [UInt8]) { self.bytes = bytes }

    mutating func parse() throws -> RecordedScoreValue {
        let result = try value(depth: 0)
        whitespace()
        guard position == bytes.count else { throw RecordedScoreInvalid.json }
        return result
    }
    private mutating func whitespace() {
        while position < bytes.count, [9, 10, 13, 32].contains(bytes[position]) { position += 1 }
    }
    private mutating func take(_ byte: UInt8) -> Bool {
        whitespace()
        guard position < bytes.count, bytes[position] == byte else { return false }
        position += 1
        return true
    }
    private mutating func value(depth: Int) throws -> RecordedScoreValue {
        values += 1
        guard values <= 20_000 else { throw RecordedScoreInvalid.json }
        whitespace()
        guard position < bytes.count else { throw RecordedScoreInvalid.json }
        if bytes[position] == 123 {
            guard depth < 4, objects < 67 else { throw RecordedScoreInvalid.json }
            objects += 1
            position += 1
            var members: [RecordedScoreMember] = []
            var keys = Set<[UInt8]>()
            if take(125) { return .object(members) }
            while true {
                guard members.count < 255 else { throw RecordedScoreInvalid.json }
                whitespace()
                let key = try string()
                guard keys.insert(Array(key.utf8)).inserted, take(58) else { throw RecordedScoreInvalid.json }
                let child = try value(depth: depth + 1)
                members.append(RecordedScoreMember(key: key, value: child))
                if take(125) { return .object(members) }
                guard take(44) else { throw RecordedScoreInvalid.json }
            }
        }
        if bytes[position] == 34 { return .text(try string()) }
        // Parse integer syntax directly: booleans, negatives, decimals, exponents,
        // overflow and nonfinite tokens are not integer millionths/usage.
        let start = position
        guard (48...57).contains(bytes[position]) else { throw RecordedScoreInvalid.json }
        var number: UInt64 = 0
        while position < bytes.count, (48...57).contains(bytes[position]) {
            let (product, overflow1) = number.multipliedReportingOverflow(by: 10)
            let (sum, overflow2) = product.addingReportingOverflow(UInt64(bytes[position] - 48))
            guard !overflow1, !overflow2 else { throw RecordedScoreInvalid.json }
            number = sum
            position += 1
        }
        guard position - start == 1 || bytes[start] != 48 else { throw RecordedScoreInvalid.json }
        return .unsigned(number)
    }
    private mutating func string() throws -> String {
        guard position < bytes.count, bytes[position] == 34 else { throw RecordedScoreInvalid.json }
        let start = position
        position += 1
        var escaped = false
        while position < bytes.count {
            // At most 1024 decoded bytes, each represented by at most six JSON
            // bytes; reject before copying or invoking Foundation's string decoder.
            guard position - start <= 6145 else { throw RecordedScoreInvalid.json }
            let byte = bytes[position]
            position += 1
            if !escaped && byte == 34 {
                let slice = bytes[start..<position]
                guard String(bytes: slice, encoding: .utf8) != nil else { throw RecordedScoreInvalid.json }
                let text = try JSONDecoder().decode(String.self, from: Data(slice))
                guard text.utf8.count <= 1024 else { throw RecordedScoreInvalid.json }
                return text
            }
            if !escaped && byte == 92 { escaped = true } else { escaped = false }
        }
        throw RecordedScoreInvalid.json
    }
}

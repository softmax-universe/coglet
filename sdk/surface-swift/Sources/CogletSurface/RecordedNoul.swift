import Foundation

/// Refusal to select an answer; no partially decoded answer is returned.
public enum RecordedNoulError: Error, Sendable, Equatable {
    case limitExceeded
    case invalidJSON
    case duplicateField
    case invalidQuestion
    case malformedResult
    case missingQuestion
}

/// Opt-in reader for the existing `coglet-llm` Journal.replay_bytes result JSON.
/// This is not a wire type, provider client, or authenticated request binding.
/// The caller owns original-request correlation, freshness, legality and grants.
public enum RecordedNoul {
    public static let maximumBytes = 1_048_576
    public static let maximumObjects = 1024
    public static let maximumValues = 8192
    public static let maximumDepth = 16
    public static let maximumLabelBytes = 1024
    public static let maximumAnswers = 255

    /// Selects one named Noul as a value for existing decision policies.
    /// Keys use decoded, exact UTF-8 identity, not Swift canonical equivalence.
    /// All JSON is checked (including duplicate fields) before any selection.
    /// Sibling answers are bounded JSON but are not validated against requests.
    public static func decode(_ data: Data, question: String) throws -> DecisionAnswer {
        guard data.count <= maximumBytes else { throw RecordedNoulError.limitExceeded }
        // Bound the caller's label before materializing an array or parsing JSON.
        guard !question.isEmpty,
              question.utf8.prefix(maximumLabelBytes + 1).count <= maximumLabelBytes else {
            throw RecordedNoulError.invalidQuestion
        }
        guard String(data: data, encoding: .utf8) != nil else { throw RecordedNoulError.invalidJSON }
        var parser = Parser(bytes: Array(data))
        let root = try parser.document()
        guard let envelope = root.object,
              Set(envelope.keys) == keys("answers", "usage"),
              let answers = envelope[key("answers")]?.object,
              answers.count <= maximumAnswers,
              let usage = envelope[key("usage")]?.object,
              Set(usage.keys) == keys("input_tokens", "cost_microunits"),
              usage[key("input_tokens")]?.uint != nil,
              usage[key("cost_microunits")]?.uint != nil else {
            throw RecordedNoulError.malformedResult
        }
        guard answers.keys.allSatisfy({ !$0.isEmpty }) else { throw RecordedNoulError.malformedResult }
        guard let selected = answers[key(question)] else { throw RecordedNoulError.missingQuestion }
        guard let answer = selected.object,
              Set(answer.keys) == keys("kind", "noul"),
              case .string(let kind)? = answer[key("kind")], kind == key("noul"),
              let probability = answer[key("noul")]?.uint,
              probability <= UInt64(DecisionProbability.scale) else {
            throw RecordedNoulError.malformedResult
        }
        // Reuse the existing probability invariant rather than introducing rounding.
        let validated = try DecisionProbability(millionths: Int(probability))
        return .noul(trueMillionths: validated.millionths)
    }

    /// Compose decoding with raw P(true) screening, inclusive at the threshold.
    /// Backend failures and decoding refusals fall back; nothing is executed.
    public static func screen(
        _ result: Result<Data, any Error>, question: String, policy: NoulScreen
    ) -> NoulScreenResult {
        switch result {
        case .failure(let error):
            return policy.screen(.failure(error))
        case .success(let bytes):
            guard let answer = try? decode(bytes, question: question) else {
                return .fallback(.malformedResult)
            }
            return policy.screen(.success(answer))
        }
    }

    private static func key(_ value: String) -> [UInt8] { Array(value.utf8) }
    private static func keys(_ values: String...) -> Set<[UInt8]> { Set(values.map(key)) }

    // No JSONSerialization/NSNumber conversion: JSON booleans never become integers,
    // numeric token spelling remains available, and Unicode keys never coalesce.
    private indirect enum Value {
        case objectValue([[UInt8]: Value])
        case array([Value])
        case string([UInt8])
        case number(String)
        case literal

        var object: [[UInt8]: Value]? {
            if case .objectValue(let value) = self { return value }
            return nil
        }
        var uint: UInt64? {
            if case .number(let token) = self { return UInt64(token) }
            return nil
        }
    }

    private struct Parser {
        let bytes: [UInt8]
        var offset = 0
        var objects = 0
        var values = 0

        mutating func document() throws -> Value {
            let result = try value(depth: 0)
            whitespace()
            guard offset == bytes.count else { throw RecordedNoulError.invalidJSON }
            return result
        }

        mutating func value(depth: Int) throws -> Value {
            values += 1
            guard depth <= maximumDepth, values <= maximumValues else {
                throw RecordedNoulError.limitExceeded
            }
            whitespace()
            guard offset < bytes.count else { throw RecordedNoulError.invalidJSON }
            switch bytes[offset] {
            case 123: // object
                objects += 1
                guard objects <= maximumObjects else { throw RecordedNoulError.limitExceeded }
                offset += 1
                var fields: [[UInt8]: Value] = [:]
                whitespace()
                if consume(125) { return .objectValue(fields) }
                while true {
                    whitespace()
                    let name = try string()
                    guard fields[name] == nil else { throw RecordedNoulError.duplicateField }
                    whitespace()
                    guard consume(58) else { throw RecordedNoulError.invalidJSON }
                    fields[name] = try value(depth: depth + 1)
                    whitespace()
                    if consume(125) { return .objectValue(fields) }
                    guard consume(44) else { throw RecordedNoulError.invalidJSON }
                }
            case 91: // array (bounded even for unselected siblings)
                offset += 1
                var elements: [Value] = []
                whitespace()
                if consume(93) { return .array(elements) }
                while true {
                    elements.append(try value(depth: depth + 1))
                    whitespace()
                    if consume(93) { return .array(elements) }
                    guard consume(44) else { throw RecordedNoulError.invalidJSON }
                }
            case 34: return .string(try string())
            case 116: try literal("true"); return .literal
            case 102: try literal("false"); return .literal
            case 110: try literal("null"); return .literal
            case 48...57:
                // The host serializer emits only unsigned integers. Reject signed,
                // fractional/exponent tokens and overflow everywhere, including usage.
                let start = offset
                if consume(48) {
                    if offset < bytes.count, (48...57).contains(bytes[offset]) {
                        throw RecordedNoulError.invalidJSON
                    }
                } else {
                    while offset < bytes.count, (48...57).contains(bytes[offset]) { offset += 1 }
                }
                let token = String(decoding: bytes[start..<offset], as: UTF8.self)
                guard UInt64(token) != nil else { throw RecordedNoulError.invalidJSON }
                return .number(token)
            default: throw RecordedNoulError.invalidJSON
            }
        }

        mutating func string() throws -> [UInt8] {
            let start = offset
            guard consume(34) else { throw RecordedNoulError.invalidJSON }
            // An escaped UTF-16 code unit consumes at most 6 source bytes. Enforce
            // this bound before JSONDecoder allocates/decodes a string.
            while offset < bytes.count {
                guard offset - start <= maximumLabelBytes * 6 + 1 else {
                    throw RecordedNoulError.limitExceeded
                }
                let byte = bytes[offset]
                offset += 1
                if byte == 34 {
                    let fragment = Data(bytes[start..<offset])
                    guard let decoded = try? JSONDecoder().decode(String.self, from: fragment) else {
                        throw RecordedNoulError.invalidJSON
                    }
                    guard decoded.utf8.count <= maximumLabelBytes else {
                        throw RecordedNoulError.limitExceeded
                    }
                    return Array(decoded.utf8)
                }
                if byte == 92 {
                    guard offset < bytes.count else { throw RecordedNoulError.invalidJSON }
                    offset += 1 // JSONDecoder validates escapes and surrogate pairing.
                } else if byte < 32 {
                    throw RecordedNoulError.invalidJSON
                }
            }
            throw RecordedNoulError.invalidJSON
        }

        mutating func literal(_ text: String) throws {
            for byte in text.utf8 {
                guard consume(byte) else { throw RecordedNoulError.invalidJSON }
            }
        }
        mutating func whitespace() {
            while offset < bytes.count, [9, 10, 13, 32].contains(bytes[offset]) { offset += 1 }
        }
        mutating func consume(_ byte: UInt8) -> Bool {
            guard offset < bytes.count, bytes[offset] == byte else { return false }
            offset += 1
            return true
        }
    }
}

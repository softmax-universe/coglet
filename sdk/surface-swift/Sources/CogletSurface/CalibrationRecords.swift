import Foundation

/// An explicit, caller-owned local answer, not a provider request or permission.
/// Menus/scales retain the existing SDK semantics; opaque values are never invoked.
public enum CalibrationAnswer<Value> {
    case choice(menu: LegalMenu<Value>, answer: Result<DecisionChoiceAnswer, any Swift.Error>)
    case score(levels: OrderedScore<Value>, answer: Result<ScoreAnswer, any Swift.Error>)
}

/// One answered question. Assign a distinct decision ID per answer and a stable,
/// versioned question identity when semantics change. No version is inferred here.
public struct CalibrationRecording<Value> {
    public let decisionID: String
    public let question: String
    public let answer: CalibrationAnswer<Value>

    public init(decisionID: String, question: String, answer: CalibrationAnswer<Value>) {
        self.decisionID = decisionID
        self.question = question
        self.answer = answer
    }
}

public enum CalibrationRecordsError: Swift.Error, Equatable {
    case invalidLimits
    case recordLimit
    case byteLimit
    case invalidIdentity
    case duplicateDecisionID
    case invalidChoice(DecisionFallbackReason)
    case invalidScore(ScoreFallbackReason)
}

/// Pure, bounded bridge to the existing tools.offline decision calibration JSONL.
/// Returns all bytes or throws, with no callbacks, input mutation, I/O or retained
/// state. All supplied data must already be authorized by the caller. This grants
/// no authority and does not establish freshness, correctness or calibration.
public struct CalibrationRecordsCollector {
    public static let maximumRecords = 8_192
    public static let maximumBytes = 8 * 1024 * 1024
    public let recordLimit: Int
    public let byteLimit: Int

    /// Limits may only be lowered from the fixed implementation bounds.
    public init(recordLimit: Int = Self.maximumRecords, byteLimit: Int = Self.maximumBytes) throws {
        guard (1...Self.maximumRecords).contains(recordLimit),
              (1...Self.maximumBytes).contains(byteLimit) else {
            throw CalibrationRecordsError.invalidLimits
        }
        self.recordLimit = recordLimit
        self.byteLimit = byteLimit
    }

    /// Complete answers go through the existing selectors at threshold zero.
    /// Retains reported confidence, including ties, zero confidence and non-argmax
    /// selections. Operational thresholds and externally assigned outcomes belong
    /// elsewhere. Empty input returns empty data, as accepted by the offline CLI.
    public func collect<Value>(_ recordings: [CalibrationRecording<Value>]) throws -> Data {
        guard recordings.count <= recordLimit else { throw CalibrationRecordsError.recordLimit }
        let choice = try DecisionRouter(thresholdMillionths: 0)
        let score = try ScoreRouter(thresholdMillionths: 0)
        var seen: Set<[UInt8]> = []
        var records: [Record] = []
        for recording in recordings {
            guard Self.validIdentity(recording.decisionID), Self.validIdentity(recording.question) else {
                throw CalibrationRecordsError.invalidIdentity
            }
            guard seen.insert(Array(recording.decisionID.utf8)).inserted else {
                throw CalibrationRecordsError.duplicateDecisionID
            }
            let confidence: Int
            switch recording.answer {
            case .choice(let menu, let answer):
                switch choice.routeChoice(answer, menu: menu) {
                case .act:
                    guard case .success(let validated) = answer else {
                        throw CalibrationRecordsError.invalidChoice(.backendError)
                    }
                    confidence = validated.confidenceMillionths
                case .fallback(let reason): throw CalibrationRecordsError.invalidChoice(reason)
                case .escalate: throw CalibrationRecordsError.invalidChoice(.malformedResult)
                }
            case .score(let levels, let answer):
                switch score.route(answer, levels: levels) {
                case .selected(let validated): confidence = validated.confidence.millionths
                case .fallback(let reason): throw CalibrationRecordsError.invalidScore(reason)
                }
            }
            records.append(Record(decisionID: recording.decisionID, question: recording.question,
                                  confidenceMillionths: confidence))
        }
        // Swift String equality/order normalizes canonically equivalent Unicode.
        // Python identities do not: use the original UTF-8 bytes for both purposes.
        records.sort { $0.decisionID.utf8.lexicographicallyPrecedes($1.decisionID.utf8) }
        var output = Data()
        for record in records {
            let line = try Self.encode(record)
            guard line.count + 1 <= byteLimit - output.count else { throw CalibrationRecordsError.byteLimit }
            output.append(line)
            output.append(0x0a)
        }
        return output
    }

    private static func validIdentity(_ value: String) -> Bool {
        // Existing offline format: 1...256 Unicode scalar values, not graphemes
        // or bytes. Whitespace/control scalars are legal and JSON-escaped as needed.
        (1...256).contains(value.unicodeScalars.count)
    }

    /// Field order matches tools/offline/calibration.md. Identity strings are
    /// JSON-escaped by the existing encoder; confidence is a JSON integer.
    private static func encode(_ record: Record) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .withoutEscapingSlashes
        func quote(_ value: String) throws -> String {
            guard let quoted = String(data: try encoder.encode(value), encoding: .utf8) else {
                throw CalibrationRecordsError.invalidIdentity
            }
            return quoted
        }
        let line = "{\"decision_id\":\(try quote(record.decisionID)),\"question\":\(try quote(record.question)),\"confidence_millionths\":\(record.confidenceMillionths)}"
        return Data(line.utf8)
    }

    private struct Record {
        let decisionID: String
        let question: String
        let confidenceMillionths: Int
    }
}

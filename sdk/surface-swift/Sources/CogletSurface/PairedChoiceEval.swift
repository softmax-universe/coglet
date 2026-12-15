import Foundation

/// Caller-owned recording, not a request or an authorization. `input` is the
/// original opaque case input (not serialized into the public evaluation file).
/// Build both menus from the same legal candidate IDs; values remain untouched.
public struct RecordedChoiceEvaluation<Value> {
    public let caseID: String
    public let input: Data
    public let menu: LegalMenu<Value>
    public let correct: String
    public let answer: Result<DecisionChoiceAnswer, any Error>

    public init(caseID: String, input: Data, menu: LegalMenu<Value>, correct: String,
                answer: Result<DecisionChoiceAnswer, any Error>) {
        self.caseID = caseID
        self.input = input
        self.menu = menu
        self.correct = correct
        self.answer = answer
    }
}

/// Explicit presentation order: never infer identity from a selected index.
public struct PairedChoiceEvaluation<Value> {
    public let forward: RecordedChoiceEvaluation<Value>
    public let reverse: RecordedChoiceEvaluation<Value>

    public init(forward: RecordedChoiceEvaluation<Value>, reverse: RecordedChoiceEvaluation<Value>) {
        self.forward = forward
        self.reverse = reverse
    }
}

public enum PairedChoiceEvalError: Error, Equatable {
    case invalidLimits
    case batchLimit
    case byteLimit
    case invalidLabel
    case duplicateCase
    case mismatchedPair
    case invalidAnswer(DecisionFallbackReason)
}

/// Opt-in, offline, value-only collector for tools/decision-eval/report.py.
/// Validates a whole bounded batch before returning any UTF-8 JSONL. No model,
/// file, network, clock, scheduling or action calls occur here. A successful
/// collection confers no authority: freshness, legality, grants and final effect
/// checks remain with the caller. Scores do not establish calibration or an
/// improvement in position bias. This does not reorder candidate identities.
public struct PairedChoiceEvalCollector {
    public static let maximumPairs = 5_000
    public static let maximumBytes = 4 * 1024 * 1024
    public let pairLimit: Int
    public let byteLimit: Int

    public init(pairLimit: Int = Self.maximumPairs, byteLimit: Int = Self.maximumBytes) throws {
        guard (1...Self.maximumPairs).contains(pairLimit),
              (1...Self.maximumBytes).contains(byteLimit) else {
            throw PairedChoiceEvalError.invalidLimits
        }
        self.pairLimit = pairLimit
        self.byteLimit = byteLimit
    }

    /// Complete distributions are validated by the existing Choice router at
    /// threshold zero. Valid low-confidence and tied distributions are retained:
    /// this evaluates the recorded chosen label, NOT a new argmax or fallback.
    /// Probabilities are integer millionths; NaN/infinity cannot be represented.
    /// The caller's operational confidence policy is deliberately not applied.
    public func collect<Value>(_ pairs: [PairedChoiceEvaluation<Value>]) throws -> Data {
        guard !pairs.isEmpty, pairs.count <= pairLimit else { throw PairedChoiceEvalError.batchLimit }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let router = try DecisionRouter(thresholdMillionths: 0)
        var seen: Set<[UInt8]> = []
        var output = Data()
        for pair in pairs {
            let f = pair.forward, r = pair.reverse
            guard Self.equal(f.caseID, r.caseID), f.input == r.input,
                  Self.equal(f.correct, r.correct),
                  f.menu.labels.map(Self.key) == r.menu.labels.reversed().map(Self.key) else {
                throw PairedChoiceEvalError.mismatchedPair
            }
            guard Self.validLabel(f.caseID), f.menu.labels.allSatisfy(Self.validLabel),
                  f.menu.candidate(forLabel: f.correct) != nil else {
                throw PairedChoiceEvalError.invalidLabel
            }
            guard seen.insert(Self.key(f.caseID)).inserted else { throw PairedChoiceEvalError.duplicateCase }
            // Validate both answers before encoding either record.
            let forwardChoice = try Self.choice(f, router: router)
            let reverseChoice = try Self.choice(r, router: router)
            for (recording, order, choice) in [(f, "forward", forwardChoice), (r, "reverse", reverseChoice)] {
                let record = Record(caseID: recording.caseID, order: order, candidates: recording.menu.labels,
                                    correct: recording.correct, choice: choice)
                let line = try encoder.encode(record)
                guard line.count < byteLimit - output.count else { throw PairedChoiceEvalError.byteLimit }
                output.append(line)
                output.append(0x0a)
            }
        }
        return output
    }

    private static func choice<Value>(_ recording: RecordedChoiceEvaluation<Value>,
                                      router: DecisionRouter) throws -> String {
        switch router.routeChoice(recording.answer, menu: recording.menu) {
        case .act(let candidate): return candidate.label
        case .fallback(let reason): throw PairedChoiceEvalError.invalidAnswer(reason)
        case .escalate: // Unreachable at threshold zero after complete validation.
            throw PairedChoiceEvalError.invalidAnswer(.malformedResult)
        }
    }

    private static func key(_ label: String) -> [UInt8] { Array(label.utf8) }
    private static func equal(_ lhs: String, _ rhs: String) -> Bool { key(lhs) == key(rhs) }

    // report.py uses Unicode scalar count and Python str.isspace, not Swift
    // grapheme count, canonical String equality or Foundation's whitespace set.
    private static func validLabel(_ label: String) -> Bool {
        let scalars = label.unicodeScalars
        return !scalars.isEmpty && scalars.count <= 128 && !scalars.allSatisfy {
            switch $0.value {
            case 9...13, 28...32, 0x85, 0xa0, 0x1680, 0x2000...0x200a,
                 0x2028, 0x2029, 0x202f, 0x205f, 0x3000: return true
            default: return false
            }
        }
    }

    private struct Record: Encodable {
        let caseID: String
        let order: String
        let candidates: [String]
        let correct: String
        let choice: String
        enum CodingKeys: String, CodingKey {
            case caseID = "case_id"
            case order, candidates, correct, choice
        }
    }
}

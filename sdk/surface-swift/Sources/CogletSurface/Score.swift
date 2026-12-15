/// Local, value-only ordered Score utility. No provider, I/O, wire registration,
/// callbacks or effects. The caller supplies a recorded answer and retains all
/// legality, authorization and fallback obligations. Matches the host decide
/// module: zero-based ordinal, 2...255 levels, byte-exact labels and millionths.
public struct ScoreLevel<Value> {
    public let label: String
    public let value: Value

    public init(label: String, value: Value) {
        self.label = label
        self.value = value
    }
}
extension ScoreLevel: Sendable where Value: Sendable {}
extension ScoreLevel: Equatable where Value: Equatable {}

public enum ScoreError: Swift.Error, Sendable, Equatable {
    case invalidLevelCount(Int)
    case invalidLabel
    case duplicateLabel(String)
}

/// Caller order defines the ordinal; levels are never sorted or inferred.
/// Values are opaque and returned unchanged, including reference identity.
public struct OrderedScore<Value> {
    public static var minimumCount: Int { 2 }
    public static var maximumCount: Int { 255 }
    public static var maximumLabelBytes: Int { 1024 }
    public let levels: [ScoreLevel<Value>]
    private let index: [[UInt8]: Int]

    public init(_ levels: [ScoreLevel<Value>]) throws {
        guard (Self.minimumCount...Self.maximumCount).contains(levels.count) else {
            throw ScoreError.invalidLevelCount(levels.count)
        }
        var index: [[UInt8]: Int] = [:]
        for (ordinal, level) in levels.enumerated() {
            let key = Array(level.label.utf8)
            guard !key.isEmpty, key.count <= Self.maximumLabelBytes else { throw ScoreError.invalidLabel }
            guard index.updateValue(ordinal, forKey: key) == nil else {
                throw ScoreError.duplicateLabel(level.label)
            }
        }
        self.levels = levels
        self.index = index
    }

    public var labels: [String] { levels.map(\.label) }

    /// Validate every number and the complete distribution before exposing a level.
    /// Entry order is irrelevant; output probabilities follow caller level order.
    fileprivate func validate(_ answer: ScoreAnswer) -> ValidatedScore<Value>? {
        guard levels.indices.contains(answer.ordinal),
              let confidence = try? DecisionProbability(millionths: answer.confidenceMillionths),
              answer.probabilities.count == levels.count else { return nil }
        var seen = Set<Int>()
        var probabilities = Array(repeating: try! DecisionProbability(millionths: 0), count: levels.count)
        var total = 0
        for entry in answer.probabilities {
            guard let ordinal = index[Array(entry.label.utf8)], seen.insert(ordinal).inserted,
                  let probability = try? DecisionProbability(millionths: entry.millionths) else { return nil }
            // At most 255 validated millionths: sum cannot overflow even a 32-bit Int.
            total += probability.millionths
            probabilities[ordinal] = probability
        }
        guard total == DecisionProbability.scale else { return nil }
        return ValidatedScore(ordinal: answer.ordinal, level: levels[answer.ordinal],
                              probabilities: probabilities, confidence: confidence)
    }
}
extension OrderedScore: Sendable where Value: Sendable {}

/// Untrusted distribution entry. An array (not a String-keyed Dictionary) retains
/// duplicates and distinct UTF-8 spellings that Swift considers canonically equal.
public struct ScoreProbabilityEntry: Sendable, Equatable {
    public let label: String
    public let millionths: Int

    public init(label: String, millionths: Int) {
        self.label = label
        self.millionths = millionths
    }
}

/// Plain recorded-answer input. Raw Ints permit malformed values to fall back
/// without trapping, clamping or conversion to a host-sized unsigned ordinal.
/// This is not a decoder or evidence that a recording is authentic/current.
public struct ScoreAnswer: Sendable, Equatable {
    public let ordinal: Int
    public let probabilities: [ScoreProbabilityEntry]
    public let confidenceMillionths: Int

    public init(ordinal: Int, probabilities: [ScoreProbabilityEntry], confidenceMillionths: Int) {
        self.ordinal = ordinal
        self.probabilities = probabilities
        self.confidenceMillionths = confidenceMillionths
    }
}

/// Constructible only by validation against the caller's exact ordered levels.
/// Confidence is backend-reported, not derived from the distribution or calibrated
/// here. As on the host, the selected ordinal need not be the distribution's mode.
public struct ValidatedScore<Value> {
    public let ordinal: Int
    public let level: ScoreLevel<Value>
    /// Complete distribution in caller level order, including zero-probability levels.
    public let probabilities: [DecisionProbability]
    public let confidence: DecisionProbability

    fileprivate init(ordinal: Int, level: ScoreLevel<Value>, probabilities: [DecisionProbability],
                     confidence: DecisionProbability) {
        self.ordinal = ordinal
        self.level = level
        self.probabilities = probabilities
        self.confidence = confidence
    }
}
extension ValidatedScore: Sendable where Value: Sendable {}
extension ValidatedScore: Equatable where Value: Equatable {}

public enum ScoreFallbackReason: Sendable, Equatable {
    case backendError
    case malformedResult
    case lowConfidence
}

/// Only `selected` carries a level. Fallback is explicit and never executes a
/// scripted baseline or escalation callback; the caller decides what to do next.
public enum ScoreRoute<Value> {
    case selected(ValidatedScore<Value>)
    case fallback(ScoreFallbackReason)
}
extension ScoreRoute: Sendable where Value: Sendable {}
extension ScoreRoute: Equatable where Value: Equatable {}

public struct ScoreRouter: Sendable, Equatable {
    public let threshold: DecisionProbability

    public init(threshold: DecisionProbability) { self.threshold = threshold }

    /// Reject invalid configuration rather than silently clamping a threshold.
    public init(thresholdMillionths: Int) throws {
        self.threshold = try DecisionProbability(millionths: thresholdMillionths)
    }

    /// Equality meets the threshold. Malformed input takes precedence over low
    /// confidence. Errors are not inspected, retried, stored or sent anywhere.
    public func route<Value>(_ answer: Result<ScoreAnswer, any Swift.Error>,
                             levels: OrderedScore<Value>) -> ScoreRoute<Value> {
        switch answer {
        case .failure: return .fallback(.backendError)
        case .success(let answer):
            guard let validated = levels.validate(answer) else { return .fallback(.malformedResult) }
            guard validated.confidence >= threshold else { return .fallback(.lowConfidence) }
            return .selected(validated)
        }
    }
}

/// Explicit ordinal normalization; labels and opaque level values are never
/// interpreted as numbers. Endpoints map to 0 and 1_000_000. Intermediate values
/// are floored to millionths BEFORE weighting, including for reversed scales.
public enum WeightedScoreNormalization: Sendable, Equatable {
    case ordinalHigherIsBetter
    case ordinalLowerIsBetter
}

/// One caller-owned atomic Score question. Weight must be positive; thresholds
/// are per-answer confidence gates, not probabilities of aggregate correctness.
public struct WeightedScoreCriterion<LevelValue> {
    public let levels: OrderedScore<LevelValue>
    public let weight: Int64
    public let normalization: WeightedScoreNormalization
    public let threshold: DecisionProbability

    public init(levels: OrderedScore<LevelValue>, weight: Int64,
                normalization: WeightedScoreNormalization, threshold: DecisionProbability) {
        self.levels = levels
        self.weight = weight
        self.normalization = normalization
        self.threshold = threshold
    }
}
extension WeightedScoreCriterion: Sendable where LevelValue: Sendable {}

/// Answers correspond positionally to criteria in caller order. No dictionary,
/// implicit missing answer, default action, callback, or provider is involved.
public struct WeightedScoreCandidate<Value> {
    public let value: Value
    public let answers: [Result<ScoreAnswer, any Swift.Error>]

    public init(value: Value, answers: [Result<ScoreAnswer, any Swift.Error>]) {
        self.value = value
        self.answers = answers
    }
}
extension WeightedScoreCandidate: Sendable where Value: Sendable {}

public enum WeightedScoreError: Swift.Error, Sendable, Equatable {
    case invalidCriterionCount(Int)
    case invalidWeight(index: Int)
    case arithmeticOverflow
}

/// Refusal carries positions only: backend errors are never inspected or stored.
/// There is no partial ranking or selected/default candidate on refusal.
public enum WeightedScoreRefusal: Sendable, Equatable {
    case invalidCandidateCount(Int)
    case answerCount(candidate: Int)
    case answer(candidate: Int, criterion: Int, reason: ScoreFallbackReason)
}

public struct WeightedScoreRanked<Value> {
    public let value: Value
    public let callerIndex: Int
    /// Exact weighted sum of normalized millionths, before division.
    public let weightedTotal: Int64
    /// Floor(weightedTotal / totalWeight), NOT a confidence or authority grant.
    public let score: DecisionProbability

    fileprivate init(value: Value, callerIndex: Int, weightedTotal: Int64,
                     score: DecisionProbability) {
        self.value = value
        self.callerIndex = callerIndex
        self.weightedTotal = weightedTotal
        self.score = score
    }
}
extension WeightedScoreRanked: Sendable where Value: Sendable {}
extension WeightedScoreRanked: Equatable where Value: Equatable {}

public enum WeightedScoreOutcome<Value> {
    /// Descending exact weighted total; ties retain caller order. Nothing executes.
    case ranked([WeightedScoreRanked<Value>])
    case refused(WeightedScoreRefusal)
}
extension WeightedScoreOutcome: Sendable where Value: Sendable {}
extension WeightedScoreOutcome: Equatable where Value: Equatable {}

/// Pure finite ordered Score composition, independent of binary Noul composites.
/// 1...255 criteria and candidates, each criterion using existing OrderedScore
/// validation. No I/O, wire schema, credentials, retries, callbacks or effects.
/// Caller owns answer provenance, candidate legality, grants and any later action.
public struct WeightedScore<LevelValue> {
    public static var maximumCount: Int { 255 }
    public let criteria: [WeightedScoreCriterion<LevelValue>]
    public let totalWeight: Int64

    /// Reject configurations whose worst-case total cannot fit Int64, even if a
    /// particular answer set would fit. This makes every accepted configuration
    /// safe for every valid ordinal, independent of platform Int width.
    public init(_ criteria: [WeightedScoreCriterion<LevelValue>]) throws {
        guard (1...Self.maximumCount).contains(criteria.count) else {
            throw WeightedScoreError.invalidCriterionCount(criteria.count)
        }
        var total: Int64 = 0
        for (index, criterion) in criteria.enumerated() {
            guard criterion.weight > 0 else { throw WeightedScoreError.invalidWeight(index: index) }
            let sum = total.addingReportingOverflow(criterion.weight)
            guard !sum.overflow else { throw WeightedScoreError.arithmeticOverflow }
            total = sum.partialValue
        }
        guard !total.multipliedReportingOverflow(by: Int64(DecisionProbability.scale)).overflow else {
            throw WeightedScoreError.arithmeticOverflow
        }
        self.criteria = criteria
        self.totalWeight = total
    }

    /// All candidates must have all answers. First refusal is deterministic in
    /// caller candidate/criterion order. A malformed answer takes precedence over
    /// its own low confidence, exactly as in ScoreRouter. No reordering of inputs.
    public func rank<Value>(_ candidates: [WeightedScoreCandidate<Value>]) -> WeightedScoreOutcome<Value> {
        guard (1...Self.maximumCount).contains(candidates.count) else {
            return .refused(.invalidCandidateCount(candidates.count))
        }
        var ranked: [WeightedScoreRanked<Value>] = []
        for (candidateIndex, candidate) in candidates.enumerated() {
            guard candidate.answers.count == criteria.count else {
                return .refused(.answerCount(candidate: candidateIndex))
            }
            var total: Int64 = 0
            for (criterionIndex, criterion) in criteria.enumerated() {
                let router = ScoreRouter(threshold: criterion.threshold)
                switch router.route(candidate.answers[criterionIndex], levels: criterion.levels) {
                case .fallback(let reason):
                    return .refused(.answer(candidate: candidateIndex, criterion: criterionIndex, reason: reason))
                case .selected(let selected):
                    let denominator = Int64(criterion.levels.levels.count - 1)
                    let ordinal = Int64(selected.ordinal)
                    let numerator: Int64
                    switch criterion.normalization {
                    case .ordinalHigherIsBetter: numerator = ordinal
                    case .ordinalLowerIsBetter: numerator = denominator - ordinal
                    }
                    // Ordinal <= 254; preflight bounds all subsequent products
                    // and sums by totalWeight * scale <= Int64.max.
                    let normalized = numerator * Int64(DecisionProbability.scale) / denominator
                    total += normalized * criterion.weight
                }
            }
            // Mean is in 0...scale by construction. Int conversion is bounded.
            let mean = try! DecisionProbability(millionths: Int(total / totalWeight))
            ranked.append(WeightedScoreRanked(value: candidate.value, callerIndex: candidateIndex,
                                             weightedTotal: total, score: mean))
        }
        ranked.sort {
            $0.weightedTotal == $1.weightedTotal
                ? $0.callerIndex < $1.callerIndex : $0.weightedTotal > $1.weightedTotal
        }
        return .ranked(ranked)
    }
}
extension WeightedScore: Sendable where LevelValue: Sendable {}

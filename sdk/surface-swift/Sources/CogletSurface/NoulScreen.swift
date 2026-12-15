/// A local screening recommendation, not a truth verdict or authorization.
/// The caller explicitly handles every case and owns any downstream work.
public enum NoulScreenResult: Sendable, Equatable {
    /// Raw P(true) meets the caller's threshold (inclusive). No call was made.
    case proceed(DecisionProbability)
    /// Valid raw P(true) is below threshold, including confident false answers.
    case skip(DecisionProbability)
    /// Backend failure, wrong answer kind, or out-of-range probability.
    case fallback(DecisionFallbackReason)
}

/// Pure, caller-owned Noul screening before a potentially expensive call.
///
/// Pass an already-recorded answer and an explicit threshold in exact integer
/// millionths. This compares P(true), NOT max(P(true), P(false)) as used by
/// `DecisionRouter.routeNoul`. A confident false therefore skips at a high
/// threshold rather than proceeding because of its certainty.
///
/// Equality proceeds, including at 0 and 1_000_000. Choosing a threshold at or
/// below 500_000 explicitly permits screening proceeds without a true majority:
/// a 50/50 answer proceeds at 500_000 but skips at 500_001. This is not a claim
/// of confidence, measured reliability, safety, or approval. In contrast, the
/// confidence router always escalates a 50/50 tie. Callers must not interpret
/// either screening or certainty as effect authority; legality, grants and safety
/// checks remain separate application responsibilities.
///
/// There are no defaults, provider calls, retries, I/O, callback execution,
/// wire changes or retained mutable state. Fallback is returned, never executed.
public struct NoulScreen: Sendable, Equatable {
    public let threshold: DecisionProbability

    public init(threshold: DecisionProbability) { self.threshold = threshold }

    /// Invalid configuration throws `DecisionError.invalidProbability`; never clamps.
    public init(thresholdMillionths: Int) throws {
        self.threshold = try DecisionProbability(millionths: thresholdMillionths)
    }

    /// Screens a caller-recorded Noul answer. Invalid answer data falls back,
    /// even at threshold zero; backend errors are never inspected or retried.
    public func screen(_ answer: Result<DecisionAnswer, any Error>) -> NoulScreenResult {
        switch answer {
        case .failure:
            return .fallback(.backendError)
        case .success(.choice):
            return .fallback(.malformedResult)
        case .success(.noul(let trueMillionths)):
            guard let probability = try? DecisionProbability(millionths: trueMillionths) else {
                return .fallback(.malformedResult)
            }
            return probability >= threshold ? .proceed(probability) : .skip(probability)
        }
    }
}

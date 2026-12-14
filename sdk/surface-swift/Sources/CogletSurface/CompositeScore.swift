/// One caller-owned atomic Noul component. IDs are matched as exact UTF-8 bytes,
/// without normalization, trimming, case folding or locale-dependent comparison.
public struct CompositeScoreComponent: Sendable, Equatable {
    public let id: String
    public let weight: Int64

    public init(id: String, weight: Int64) {
        self.id = id
        self.weight = weight
    }
}

/// One untrusted recorded answer. An array preserves duplicates and byte-distinct
/// Unicode IDs that Swift String-keyed dictionaries would otherwise coalesce.
public struct CompositeScoreValue: Sendable, Equatable {
    public let id: String
    public let answer: DecisionAnswer

    public init(id: String, answer: DecisionAnswer) {
        self.id = id
        self.answer = answer
    }
}

public enum CompositeScoreError: Error, Sendable, Equatable {
    case invalidComponentCount
    case invalidID
    case duplicateID
    case invalidWeight
    case overflow
    case backendError
    /// Wrong kind, out-of-range probability, duplicate, missing or extra ID.
    case malformedAnswer
}

/// Pure local weighted composition of 1...255 atomic Noul answers, not an ordered
/// Score answer or a provider client. No callbacks, I/O, retries or effect approval.
/// A score conveys no grant, legality, calibration or execution authority.
///
/// Each weight is an integer in 1...Int64.max. Both the total weight and weighted
/// numerator must fit Int64; checked arithmetic rejects overflow rather than
/// wrapping, clamping, converting to floating point or rescaling weights.
///
/// The result is floor(sum(p_i * w_i) / sum(w_i)), in integer millionths. All terms
/// are nonnegative, so integer division rounds down exactly once, after summation.
/// In particular, zero probabilities are valid (an all-zero answer scores zero);
/// zero total *weight* is not. Answer probabilities need not sum to one: these are
/// independent atomic questions, not a mutually exclusive distribution.
///
/// Replaying identical IDs, integer weights and recorded answers gives the same
/// score or refusal regardless of component/answer ordering. Fixed-width Int64
/// arithmetic makes the accumulation bounds independent of the host's Int width.
public struct CompositeScore: Sendable {
    public static let maximumCount = 255
    public static let maximumIDBytes = 1024
    public static let maximumWeight = Int64.max

    public let components: [CompositeScoreComponent]
    private let weights: [[UInt8]: Int64]
    private let totalWeight: Int64

    public init(_ components: [CompositeScoreComponent]) throws {
        guard (1...Self.maximumCount).contains(components.count) else {
            throw CompositeScoreError.invalidComponentCount
        }
        var weights: [[UInt8]: Int64] = [:]
        var total: Int64 = 0
        for component in components {
            let key = Array(component.id.utf8)
            guard !key.isEmpty, key.count <= Self.maximumIDBytes else {
                throw CompositeScoreError.invalidID
            }
            guard weights[key] == nil else { throw CompositeScoreError.duplicateID }
            guard component.weight > 0 else { throw CompositeScoreError.invalidWeight }
            let addition = total.addingReportingOverflow(component.weight)
            guard !addition.overflow else { throw CompositeScoreError.overflow }
            total = addition.partialValue
            weights[key] = component.weight
        }
        guard total > 0 else { throw CompositeScoreError.invalidWeight }
        self.components = components
        self.weights = weights
        self.totalWeight = total
    }

    /// Rejects backend failures and malformed values; never returns a partial score.
    /// The caller retains ownership of all inputs. Only Noul answers are accepted.
    public func score(
        _ result: Result<[CompositeScoreValue], any Error>
    ) throws -> DecisionProbability {
        guard case .success(let values) = result else { throw CompositeScoreError.backendError }
        guard values.count == components.count else { throw CompositeScoreError.malformedAnswer }
        var seen: Set<[UInt8]> = []
        var numerator: Int64 = 0
        for value in values {
            let key = Array(value.id.utf8)
            guard let weight = weights[key], seen.insert(key).inserted,
                  case .noul(let probability) = value.answer,
                  (0...DecisionProbability.scale).contains(probability) else {
                throw CompositeScoreError.malformedAnswer
            }
            let product = Int64(probability).multipliedReportingOverflow(by: weight)
            guard !product.overflow else { throw CompositeScoreError.overflow }
            let addition = numerator.addingReportingOverflow(product.partialValue)
            guard !addition.overflow else { throw CompositeScoreError.overflow }
            numerator = addition.partialValue
        }
        // Exact coverage follows from count, membership and uniqueness above.
        return try DecisionProbability(millionths: Int(numerator / totalWeight))
    }
}

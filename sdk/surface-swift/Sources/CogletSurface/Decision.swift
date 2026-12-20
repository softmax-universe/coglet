import Foundation

// Local, value-only decision helpers: legal-menu choice and confidence routing.
//
// This is an optional utility. It is NOT a wire capability, a provider integration,
// a guest SDK or a `decide.ask` client: it performs no I/O, retries, credential
// access or effect execution, and it registers no new public wire type. The caller
// obtains an answer by whatever means it owns (for example a journal-recorded
// `decide.ask` result) and passes it in as a value. Legality, grants and the
// effect itself stay with the caller; selecting a candidate only returns the
// caller-owned value and never invokes anything stored in it.
//
// Conventions mirror the Rust host `coglet-llm` decide module: menus hold 2...255
// non-empty, unique labels of at most 1024 UTF-8 bytes, and probabilities are exact
// integer millionths in 0...1_000_000 (no floating point, no NaN).

/// Exact probability in 0...1_000_000 millionths.
public struct DecisionProbability: Sendable, Equatable, Hashable, Comparable {
    public static let scale = 1_000_000
    public let millionths: Int

    /// Throws `DecisionError.invalidProbability` outside 0...1_000_000.
    public init(millionths: Int) throws {
        guard (0...Self.scale).contains(millionths) else { throw DecisionError.invalidProbability }
        self.millionths = millionths
    }

    public static func < (lhs: Self, rhs: Self) -> Bool { lhs.millionths < rhs.millionths }
}

public enum DecisionError: Error, Sendable, Equatable {
    /// Probability or threshold outside 0...1_000_000 millionths.
    case invalidProbability
    /// Menu does not have 2...255 candidates.
    case invalidMenuSize(Int)
    /// A label is empty or longer than 1024 UTF-8 bytes.
    case invalidLabel
    /// Two candidates share a label (compared as exact UTF-8 bytes).
    case duplicateLabel(String)
}

/// One complete legal action built by the caller, tagged with the label shown to the
/// decision backend. `value` is opaque to this module and is never called or inspected.
public struct DecisionCandidate<Value> {
    public let label: String
    public let value: Value

    public init(label: String, value: Value) {
        self.label = label
        self.value = value
    }
}
extension DecisionCandidate: Sendable where Value: Sendable {}
extension DecisionCandidate: Equatable where Value: Equatable {}

/// Validated, ordered menu of caller-owned candidates. The caller, not the model,
/// owns legality: build the menu only from actions that are legal right now.
public struct LegalMenu<Value> {
    public static var minimumCount: Int { 2 }
    public static var maximumCount: Int { 255 }
    public static var maximumLabelBytes: Int { 1024 }

    public let candidates: [DecisionCandidate<Value>]
    private let index: [[UInt8]: Int]

    public init(_ candidates: [DecisionCandidate<Value>]) throws {
        guard (Self.minimumCount...Self.maximumCount).contains(candidates.count) else {
            throw DecisionError.invalidMenuSize(candidates.count)
        }
        var index: [[UInt8]: Int] = [:]
        index.reserveCapacity(candidates.count)
        for (position, candidate) in candidates.enumerated() {
            let key = Array(candidate.label.utf8)
            guard !key.isEmpty, key.count <= Self.maximumLabelBytes else { throw DecisionError.invalidLabel }
            guard index.updateValue(position, forKey: key) == nil else {
                throw DecisionError.duplicateLabel(candidate.label)
            }
        }
        self.candidates = candidates
        self.index = index
    }

    /// The labels to offer, in caller order.
    public var labels: [String] { candidates.map(\.label) }

    /// Exact (byte-wise) label lookup. Returns the stored caller-owned candidate.
    public func candidate(forLabel label: String) -> DecisionCandidate<Value>? {
        index[Array(label.utf8)].map { candidates[$0] }
    }
}
extension LegalMenu: Sendable where Value: Sendable {}

/// One untrusted distribution entry. An array, rather than a String-keyed dictionary,
/// preserves byte-distinct Unicode labels and allows duplicate entries to be rejected.
public struct DecisionLabelProbability: Sendable, Equatable {
    public let label: String
    public let millionths: Int

    public init(label: String, millionths: Int) {
        self.label = label
        self.millionths = millionths
    }
}

/// Full local choice answer; not a wire type or provider client. All probabilities
/// and confidence are untrusted integer millionths. Confidence is backend-reported;
/// it need not equal the chosen label's probability or imply a calibrated guarantee.
public struct DecisionChoiceAnswer: Sendable, Equatable {
    public let label: String
    public let confidenceMillionths: Int
    public let probabilities: [DecisionLabelProbability]

    public init(label: String, confidenceMillionths: Int, probabilities: [DecisionLabelProbability]) {
        self.label = label
        self.confidenceMillionths = confidenceMillionths
        self.probabilities = probabilities
    }
}

/// A caller-supplied answer as plain values (typically read from a recorded
/// `decide.ask` result). Numbers are untrusted `Int`s so out-of-range input is
/// routed as malformed instead of being trapped or silently clamped.
public enum DecisionAnswer: Sendable, Equatable {
    /// Selected label and the backend's reported confidence in millionths.
    case choice(label: String, confidenceMillionths: Int)
    /// Probability that the statement is true, in millionths.
    case noul(trueMillionths: Int)
}

/// Why routing did not act. Backend/shape problems fall back; only an otherwise
/// well-formed answer below the threshold escalates.
public enum DecisionFallbackReason: Sendable, Equatable {
    /// The caller reported that the decision backend failed (never retried here).
    case backendError
    /// Wrong answer kind, or a probability outside 0...1_000_000.
    case malformedResult
    /// The chosen label is not on the menu that was offered.
    case unofferedChoice
}

public enum DecisionEscalationReason: Sendable, Equatable {
    /// Confidence is strictly below the threshold.
    case lowConfidence
}

/// Outcome of routing a choice answer. `act` is the only case carrying a candidate
/// and it returns the exact caller-owned one; nothing is executed.
public enum DecisionRoute<Value> {
    case act(DecisionCandidate<Value>)
    /// Use the caller's scripted baseline.
    case fallback(DecisionFallbackReason)
    /// Hand the case to the caller's slower path (LLM coglet, ticket, attention, user).
    case escalate(DecisionEscalationReason)
}
extension DecisionRoute: Sendable where Value: Sendable {}
extension DecisionRoute: Equatable where Value: Equatable {}

/// Outcome of routing a Noul (true/false) answer.
public enum DecisionNoulRoute: Sendable, Equatable {
    /// Confident verdict. `false` is a confident rejection, never an approval.
    case confident(verdict: Bool)
    case fallback(DecisionFallbackReason)
    case escalate(DecisionEscalationReason)

    /// True only for a confident `true`. A confident false, fallback or escalation is not approval.
    public var isApproval: Bool {
        if case .confident(verdict: true) = self { return true }
        return false
    }
}

/// Confidence router with an integer-millionths threshold (`confidence >= threshold` acts).
/// Hold the threshold in caller configuration so it can be tuned without code changes.
public struct DecisionRouter: Sendable, Equatable {
    public let threshold: DecisionProbability

    public init(threshold: DecisionProbability) { self.threshold = threshold }

    /// Throws `DecisionError.invalidProbability` outside 0...1_000_000.
    public init(thresholdMillionths: Int) throws {
        self.threshold = try DecisionProbability(millionths: thresholdMillionths)
    }

    /// Legacy confidence-only choice routing, preserved for source compatibility.
    /// Validates the selected label and confidence, NOT a full distribution. Prefer
    /// `routeChoice(_:menu:)` for untrusted full answers; callers of this legacy entry
    /// point remain responsible for validating any distribution before calling it.
    /// Pass `.failure` for backend errors; nothing is inspected or retried.
    public func route<Value>(
        _ answer: Result<DecisionAnswer, any Error>,
        menu: LegalMenu<Value>
    ) -> DecisionRoute<Value> {
        switch answer {
        case .failure:
            return .fallback(.backendError)
        case .success(.noul):
            return .fallback(.malformedResult)
        case .success(.choice(let label, let confidenceMillionths)):
            guard let confidence = try? DecisionProbability(millionths: confidenceMillionths) else {
                return .fallback(.malformedResult)
            }
            guard let candidate = menu.candidate(forLabel: label) else {
                return .fallback(.unofferedChoice)
            }
            return confidence >= threshold ? .act(candidate) : .escalate(.lowConfidence)
        }
    }

    /// Routes a full choice answer. Distribution labels must cover the menu exactly
    /// once, compared as UTF-8 bytes (no Unicode normalization), and probabilities
    /// must be in range and sum to exactly 1_000_000. Malformed distributions fall
    /// back before selection or threshold routing. No candidate callback is executed.
    public func routeChoice<Value>(
        _ answer: Result<DecisionChoiceAnswer, any Error>,
        menu: LegalMenu<Value>
    ) -> DecisionRoute<Value> {
        switch answer {
        case .failure:
            return .fallback(.backendError)
        case .success(let answer):
            guard let confidence = try? DecisionProbability(millionths: answer.confidenceMillionths),
                  answer.probabilities.count == menu.candidates.count else {
                return .fallback(.malformedResult)
            }
            var seen: Set<[UInt8]> = []
            var total = 0
            for entry in answer.probabilities {
                guard (0...DecisionProbability.scale).contains(entry.millionths),
                      menu.candidate(forLabel: entry.label) != nil,
                      seen.insert(Array(entry.label.utf8)).inserted else {
                    return .fallback(.malformedResult)
                }
                // At most 255 entries, each <= 1_000_000: no Int overflow.
                total += entry.millionths
            }
            guard total == DecisionProbability.scale else { return .fallback(.malformedResult) }
            guard let candidate = menu.candidate(forLabel: answer.label) else {
                return .fallback(.unofferedChoice)
            }
            return confidence >= threshold ? .act(candidate) : .escalate(.lowConfidence)
        }
    }

    /// Routes one Noul answer. Certainty is max(P(true), P(false)); the verdict is still
    /// `P(true) > P(false)`, so a confident false is reported as `.confident(verdict: false)`.
    /// An exact 50/50 answer has no verdict and always escalates as low confidence,
    /// even at a permissive threshold. This classification never grants effect authority.
    public func routeNoul(_ answer: Result<DecisionAnswer, any Error>) -> DecisionNoulRoute {
        switch answer {
        case .failure:
            return .fallback(.backendError)
        case .success(.choice):
            return .fallback(.malformedResult)
        case .success(.noul(let trueMillionths)):
            guard let probability = try? DecisionProbability(millionths: trueMillionths) else {
                return .fallback(.malformedResult)
            }
            let certainty = max(probability.millionths, DecisionProbability.scale - probability.millionths)
            guard probability.millionths != DecisionProbability.scale / 2,
                  certainty >= threshold.millionths else { return .escalate(.lowConfidence) }
            return .confident(verdict: probability.millionths > DecisionProbability.scale / 2)
        }
    }
}

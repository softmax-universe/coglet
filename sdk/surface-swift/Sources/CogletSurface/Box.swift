/// The only supported coordinate convention. Coordinates are exact integer pixel
/// edges with origin at the image's top-left; x increases right, y increases down.
/// The rectangle is [left, right) x [top, bottom). Right/bottom may equal the image
/// width/height. No normalized, inclusive, center/size or rotated units are inferred.
public enum BoxCoordinates: Sendable, Equatable {
    case topLeftHalfOpenIntegerPixels
}

public enum BoxError: Swift.Error, Sendable, Equatable {
    case invalidDimensions
    case invalidBinding
}

/// Caller-owned image and optional expected recording bindings. This is local
/// configuration, not a wire request, authenticity check, or authorization grant.
public struct BoxContext: Sendable, Equatable {
    /// Each dimension is bounded independently. No image allocation is performed.
    public static let maximumDimension = 1_000_000
    public static let maximumBindingBytes = 1024
    public let width: Int
    public let height: Int
    public let coordinates: BoxCoordinates
    public let requestID: String?
    public let questionID: String?

    public init(width: Int, height: Int, coordinates: BoxCoordinates,
                requestID: String? = nil, questionID: String? = nil) throws {
        guard (1...Self.maximumDimension).contains(width),
              (1...Self.maximumDimension).contains(height) else { throw BoxError.invalidDimensions }
        guard Self.validBinding(requestID), Self.validBinding(questionID) else { throw BoxError.invalidBinding }
        self.width = width
        self.height = height
        self.coordinates = coordinates
        self.requestID = requestID
        self.questionID = questionID
    }

    fileprivate static func validBinding(_ value: String?) -> Bool {
        guard let value else { return true }
        return !value.isEmpty && value.utf8.count <= maximumBindingBytes
    }
}

/// Untrusted recorded edges in the caller-declared convention. Int extremes are
/// accepted as input values, then refused without arithmetic, conversion or clamp.
public struct BoxEdges: Sendable, Equatable {
    public let left: Int
    public let top: Int
    public let right: Int
    public let bottom: Int

    public init(left: Int, top: Int, right: Int, bottom: Int) {
        self.left = left
        self.top = top
        self.right = right
        self.bottom = bottom
    }
}

/// Plain values, not a provider binding or decoder. The caller must reject wrong
/// answer kinds and noninteger/NaN/infinite numbers at its decoding boundary;
/// never round or coerce them into these exact integer fields. Nil fields preserve
/// missing data for explicit refusal. Confidence uses DecisionProbability's exact
/// millionths, not percent, normalized floating point, or a grounding guarantee.
public struct BoxAnswer: Sendable, Equatable {
    public let edges: BoxEdges?
    public let confidenceMillionths: Int?
    public let requestID: String?
    public let questionID: String?

    public init(edges: BoxEdges?, confidenceMillionths: Int?,
                requestID: String? = nil, questionID: String? = nil) {
        self.edges = edges
        self.confidenceMillionths = confidenceMillionths
        self.requestID = requestID
        self.questionID = questionID
    }
}

/// Constructible only after full validation. Selection proves local shape and
/// threshold checks, not that the rectangle grounds the intended object or that
/// any effect is legal. The caller retains privacy, freshness and authority checks.
public struct ValidatedBox: Sendable, Equatable {
    public let edges: BoxEdges
    public let context: BoxContext
    public let confidence: DecisionProbability
    public var width: Int { edges.right - edges.left }
    public var height: Int { edges.bottom - edges.top }
    /// At most 10^12 pixels; UInt64 avoids host-sized Int multiplication overflow.
    public var areaPixels: UInt64 { UInt64(width) * UInt64(height) }

    fileprivate init(edges: BoxEdges, context: BoxContext, confidence: DecisionProbability) {
        self.edges = edges
        self.context = context
        self.confidence = confidence
    }
}

public enum BoxRefusal: Sendable, Equatable {
    case backendError
    case missingAnswer
    case malformedResult
    /// An expected ID is missing or differs as exact UTF-8 bytes.
    case bindingMismatch
}

/// Only selected carries geometry. Refusal/escalation never invokes a fallback,
/// provider, callback or effect. No state is retained between evaluations.
public enum BoxRoute: Sendable, Equatable {
    case selected(ValidatedBox)
    case refuse(BoxRefusal)
    case escalate(DecisionEscalationReason)
}

public struct BoxRouter: Sendable, Equatable {
    public let threshold: DecisionProbability

    public init(threshold: DecisionProbability) { self.threshold = threshold }

    /// Invalid configuration throws DecisionError.invalidProbability; no clamping.
    public init(thresholdMillionths: Int) throws {
        self.threshold = try DecisionProbability(millionths: thresholdMillionths)
    }

    /// Validate shape and bindings before confidence routing. Equality meets the
    /// threshold. An expected request/question ID requires a byte-exact answer ID;
    /// absent expectations do not authenticate an answer's IDs. The caller declares
    /// the recording's units in context; this helper cannot detect mislabelled units.
    public func route(_ answer: Result<BoxAnswer?, any Swift.Error>, context: BoxContext) -> BoxRoute {
        switch answer {
        case .failure: return .refuse(.backendError)
        case .success(nil): return .refuse(.missingAnswer)
        case .success(let answer?):
            guard let edges = answer.edges,
                  let rawConfidence = answer.confidenceMillionths,
                  let confidence = try? DecisionProbability(millionths: rawConfidence),
                  BoxContext.validBinding(answer.requestID), BoxContext.validBinding(answer.questionID),
                  edges.left >= 0, edges.top >= 0,
                  edges.left < edges.right, edges.top < edges.bottom,
                  edges.right <= context.width, edges.bottom <= context.height else {
                return .refuse(.malformedResult)
            }
            // Compare without Swift String's canonical Unicode equivalence.
            for (expected, actual) in [(context.requestID, answer.requestID),
                                       (context.questionID, answer.questionID)] {
                if let expected {
                    guard let actual, expected.utf8.elementsEqual(actual.utf8) else {
                        return .refuse(.bindingMismatch)
                    }
                }
            }
            guard confidence >= threshold else { return .escalate(.lowConfidence) }
            return .selected(ValidatedBox(edges: edges, context: context, confidence: confidence))
        }
    }
}

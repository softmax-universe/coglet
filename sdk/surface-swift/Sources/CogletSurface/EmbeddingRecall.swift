/// Atomic refusals from recorded-vector recall. No input is changed on refusal.
public enum EmbeddingRecallError: Error, Sendable, Equatable {
    case limit(String)
    case invalidID
    case duplicateID
    case dimensionMismatch
    case nonFinite
    case zeroVector
    case invalidBounds
}

/// Already-authorized caller data. `baseScore` is caller-computed lexical/tag
/// relevance; the vector is a recorded adapter result, not authoritative state.
public struct EmbeddingRecallRecord: Sendable, Equatable, Codable {
    public let id: String
    public let vector: [Double]
    public let baseScore: Double
    public let weight: Double

    public init(id: String, vector: [Double], baseScore: Double = 0, weight: Double = 1) {
        self.id = id
        self.vector = vector
        self.baseScore = baseScore
        self.weight = weight
    }
}

/// Explicit recorded query and caller calibration; no model or clock is consulted.
public struct EmbeddingRecallQuery: Sendable, Equatable, Codable {
    public let vector: [Double]
    public let baselineSimilarity: Double
    public let embeddingWeight: Double
    public let limit: Int

    public init(vector: [Double], baselineSimilarity: Double, embeddingWeight: Double = 1,
                limit: Int = 8) {
        self.vector = vector
        self.baselineSimilarity = baselineSimilarity
        self.embeddingWeight = embeddingWeight
        self.limit = limit
    }
}

public struct EmbeddingRecallHit: Sendable, Equatable, Codable {
    public let id: String
    public let similarity: Double
    public let score: Double
}

/// Pure, opt-in selection over bounded recorded vectors. The caller authorizes
/// the entire pool first and explicitly decides whether to render any hit.
/// No persistence, provider, network, touch, forgetting, prompt injection or new
/// access authority. Replay retains records plus query, not just selected IDs.
public enum EmbeddingRecall {
    public static let maximumRecords = 2048
    public static let maximumDimensions = 4096
    /// Includes the query. Bounds normalization work and temporary storage.
    public static let maximumComponents = 1_048_576
    public static let maximumIDBytes = 128
    public static let maximumHits = 8
    public static let maximumWeight: Double = 100
    public static let maximumBaseScore: Double = 1_000_000

    /// score = (baseScore + max(0, cosine - baseline) * embeddingWeight) * weight.
    /// Only positive scores participate. Sort descending score, then ascending
    /// raw UTF-8 ID (no Unicode normalization), independent of input order.
    /// Every input is validated even with limit zero or a zero scoring weight.
    public static func select(_ records: [EmbeddingRecallRecord], query: EmbeddingRecallQuery)
        throws -> [EmbeddingRecallHit] {
        guard records.count <= maximumRecords else { throw EmbeddingRecallError.limit("records") }
        guard (0...maximumHits).contains(query.limit) else { throw EmbeddingRecallError.limit("output") }
        guard (1...maximumDimensions).contains(query.vector.count) else {
            throw EmbeddingRecallError.limit("dimensions")
        }
        guard query.baselineSimilarity.isFinite, query.embeddingWeight.isFinite else {
            throw EmbeddingRecallError.nonFinite
        }
        guard (-1...1).contains(query.baselineSimilarity),
              (0...maximumWeight).contains(query.embeddingWeight) else {
            throw EmbeddingRecallError.invalidBounds
        }
        var components = query.vector.count
        var ids = Set<[UInt8]>()
        // Bound and validate all metadata before allocating normalized vectors.
        for record in records {
            guard record.id.utf8.prefix(maximumIDBytes + 1).count <= maximumIDBytes else {
                throw EmbeddingRecallError.limit("id")
            }
            guard !record.id.isEmpty,
                  !record.id.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else {
                throw EmbeddingRecallError.invalidID
            }
            guard ids.insert(Array(record.id.utf8)).inserted else { throw EmbeddingRecallError.duplicateID }
            guard record.vector.count == query.vector.count else { throw EmbeddingRecallError.dimensionMismatch }
            guard record.vector.count <= maximumComponents - components else {
                throw EmbeddingRecallError.limit("components")
            }
            components += record.vector.count
            guard record.baseScore.isFinite, record.weight.isFinite else { throw EmbeddingRecallError.nonFinite }
            guard (0...maximumBaseScore).contains(record.baseScore), (0...maximumWeight).contains(record.weight) else {
                throw EmbeddingRecallError.invalidBounds
            }
        }
        let queryUnit = try unit(query.vector)
        let units = try records.map { try unit($0.vector) }
        var hits: [EmbeddingRecallHit] = []
        for (index, record) in records.enumerated() {
            // Fixed component order; no parallel reductions or randomized hashing.
            var dot: Double = 0
            for dimension in queryUnit.indices { dot += queryUnit[dimension] * units[index][dimension] }
            let similarity = max(-1, min(1, dot))
            let score = (record.baseScore + max(0, similarity - query.baselineSimilarity)
                         * query.embeddingWeight) * record.weight
            if score > 0 { hits.append(EmbeddingRecallHit(id: record.id, similarity: similarity, score: score)) }
        }
        hits.sort {
            if $0.score != $1.score { return $0.score > $1.score }
            return $0.id.utf8.lexicographicallyPrecedes($1.id.utf8)
        }
        return Array(hits.prefix(query.limit))
    }

    private static func unit(_ vector: [Double]) throws -> [Double] {
        var scale: Double = 0
        for value in vector {
            guard value.isFinite else { throw EmbeddingRecallError.nonFinite }
            scale = max(scale, abs(value))
        }
        guard scale > 0 else { throw EmbeddingRecallError.zeroVector }
        // Scaling first avoids overflow for finite huge values and underflow for
        // subnormals. Sum is in [1, maximumDimensions], so sqrt/division are safe.
        let scaled = vector.map { $0 / scale }
        var squared: Double = 0
        for value in scaled { squared += value * value }
        let norm = squared.squareRoot()
        return scaled.map { $0 / norm }
    }
}

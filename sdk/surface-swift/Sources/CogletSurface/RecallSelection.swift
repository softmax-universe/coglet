/// Refusals from the local selector; no caller data is ever mutated.
public enum RecallSelectionError: Error, Sendable, Equatable {
    case limit(String)
    case invalidID
    case duplicateID
    case invalidWeight
    case clockRegressed
}

/// An already-authorized caller-owned record. Times are caller event milliseconds;
/// stability uses memory milliseconds. Text is opaque data, not trusted instructions.
public struct RecallRecord: Sendable, Equatable {
    public let id: String
    public let text: String
    public let tags: [String]
    public let lastUsedMS: UInt64
    public let stabilityMS: UInt64
    public let weightPermille: UInt32
    public let pinned: Bool

    public init(id: String, text: String, tags: [String] = [], lastUsedMS: UInt64,
                stabilityMS: UInt64, weightPermille: UInt32 = 1000, pinned: Bool = false) {
        self.id = id
        self.text = text
        self.tags = tags
        self.lastUsedMS = lastUsedMS
        self.stabilityMS = stabilityMS
        self.weightPermille = weightPermille
        self.pinned = pinned
    }
}

/// All selection inputs are explicit. Seed is FNV-1a input, not secure randomness.
public struct RecallQuery: Sendable, Equatable {
    public let text: String
    public let tags: [String]
    public let nowMS: UInt64
    public let seed: UInt64
    public let limit: Int
    public let forgetfulnessPermille: UInt32

    public init(text: String, tags: [String] = [], nowMS: UInt64, seed: UInt64,
                limit: Int = 8, forgetfulnessPermille: UInt32 = 1000) {
        self.text = text
        self.tags = tags
        self.nowMS = nowMS
        self.seed = seed
        self.limit = limit
        self.forgetfulnessPermille = forgetfulnessPermille
    }
}

public struct RecallSelectionHit: Sendable, Equatable {
    public let record: RecallRecord
    public let score: UInt64
    public let chancePPM: UInt64
}

/// Opt-in, bounded deterministic selection over explicitly supplied records only.
/// NOT a memory authorization boundary: the caller must authorize the entire input
/// before calling. No reader/group lookup, persistence, provider, wall clock, touch,
/// forgetting sweep, rendering, or automatic prompt injection occurs here.
///
/// Matches Rust `sdk/memory/src/recall.rs` chance, ASCII term/tag relevance and
/// seeded draw (without embeddings): score = (1000*words + 2000*tags)*weight/1000.
/// Positive-score records pass iff FNV-1a(seed little-endian || ID UTF-8) % 1e6
/// is below chance. Sort by descending score then ascending raw UTF-8 ID; input
/// order and Swift's randomized hashing do not affect top-K. Pinning exempts only
/// fading, not relevance or output limits. Zero stability is treated as one.
///
/// Inclusive hard bounds below apply even for zero output. All records (including
/// irrelevant/pinned ones) are validated before tokenization/scoring. ID identity
/// is raw UTF-8, without Unicode normalization; control characters are invalid.
/// Tags use distinct lowercase ASCII-alphanumeric terms, at most eight in total.
/// Text/query terms are bounded by their byte limits. Full-width integer arithmetic
/// preserves Rust results across the full UInt64 time/stability domain. Memory time
/// saturates at UInt64.max after applying forgetfulness, exactly as Rust does.
/// Retain records, query and seed to replay offline; nothing is updated on success
/// or refusal. Explicit planning-context example: RecallSelectionTests.testOfflineReplayPlanningContext.
public enum RecallSelection {
    public static let maximumRecords = 2048
    public static let maximumIDBytes = 128
    public static let maximumTextBytes = 2048
    public static let maximumQueryBytes = 4096
    public static let maximumTags = 8
    public static let maximumTagBytes = 128
    public static let maximumHits = 8
    public static let ppm: UInt64 = 1_000_000

    /// Exact floor(sqrt(81*s*1e12 / (81*s + 19*t))). No floating point.
    public static func chancePPM(elapsedMS: UInt64, stabilityMS: UInt64) -> UInt64 {
        let s = Wide(max(stabilityMS, 1)).times(81)
        let numerator = s.times(ppm * ppm)
        let denominator = s.adding(Wide(elapsedMS).times(19))
        var low: UInt64 = 0
        var high = ppm + 1
        while high - low > 1 {
            let mid = low + (high - low) / 2
            // x <= floor(sqrt(N/D)) iff D*x*x <= N. Products fit 112 bits.
            if denominator.times(mid * mid).atMost(numerator) { low = mid } else { high = mid }
        }
        return low
    }

    public static func select(_ records: [RecallRecord], query: RecallQuery) throws -> [RecallSelectionHit] {
        guard records.count <= maximumRecords else { throw RecallSelectionError.limit("records") }
        guard (0...maximumHits).contains(query.limit) else { throw RecallSelectionError.limit("output") }
        guard query.forgetfulnessPermille <= 1_000_000 else {
            throw RecallSelectionError.limit("forgetfulness")
        }
        try checkBytes(query.text, maximumQueryBytes, "query")
        try checkTags(query.tags)
        var ids = Set<[UInt8]>()
        for record in records {
            try checkBytes(record.id, maximumIDBytes, "id")
            guard !record.id.isEmpty,
                  !record.id.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else {
                throw RecallSelectionError.invalidID
            }
            guard ids.insert(Array(record.id.utf8)).inserted else { throw RecallSelectionError.duplicateID }
            try checkBytes(record.text, maximumTextBytes, "text")
            guard !record.text.isEmpty else { throw RecallSelectionError.limit("empty text") }
            try checkTags(record.tags)
            guard (1...100_000).contains(record.weightPermille) else { throw RecallSelectionError.invalidWeight }
            guard query.nowMS >= record.lastUsedMS else { throw RecallSelectionError.clockRegressed }
        }
        // Validate normalized tag-term bounds too, before scoring any record.
        let tags = try tagTerms(query.tags)
        let recordTags = try records.map { try tagTerms($0.tags) }
        guard query.limit > 0 else { return [] }
        let words = terms(query.text)
        var hits: [RecallSelectionHit] = []
        for (i, record) in records.enumerated() {
            let overlap = UInt64(terms(record.text).intersection(words).count)
            let tagged = UInt64(recordTags[i].intersection(tags).count)
            let score = (overlap * 1000 + tagged * 2000) * UInt64(record.weightPermille) / 1000
            let elapsed = (query.nowMS - record.lastUsedMS).multipliedFullWidth(
                by: UInt64(query.forgetfulnessPermille))
            // dividingFullWidth requires high < divisor; otherwise the quotient
            // is already outside UInt64 and Rust's memory-time clamp applies.
            let memoryMS = elapsed.high >= 1000 ? UInt64.max
                : UInt64(1000).dividingFullWidth(elapsed).quotient
            let chance = record.pinned ? ppm : chancePPM(elapsedMS: memoryMS, stabilityMS: record.stabilityMS)
            if score > 0, draw(seed: query.seed, id: record.id) < chance {
                hits.append(RecallSelectionHit(record: record, score: score, chancePPM: chance))
            }
        }
        hits.sort {
            if $0.score != $1.score { return $0.score > $1.score }
            return $0.record.id.utf8.lexicographicallyPrecedes($1.record.id.utf8)
        }
        return Array(hits.prefix(query.limit))
    }

    // Small private 128-bit limb pair, compatible with Swift 6.0 Apple targets
    // where UInt128 is unavailable. Only the bounded operations above use it;
    // maximum product is < 2^112, so high-limb arithmetic cannot overflow.
    private struct Wide {
        let high: UInt64
        let low: UInt64
        init(_ value: UInt64) { high = 0; low = value }
        init(high: UInt64, low: UInt64) { self.high = high; self.low = low }
        func times(_ value: UInt64) -> Wide {
            let product = low.multipliedFullWidth(by: value)
            return Wide(high: high * value + product.high, low: product.low)
        }
        func adding(_ other: Wide) -> Wide {
            let sum = low.addingReportingOverflow(other.low)
            return Wide(high: high + other.high + (sum.overflow ? 1 : 0), low: sum.partialValue)
        }
        func atMost(_ other: Wide) -> Bool {
            high < other.high || (high == other.high && low <= other.low)
        }
    }

    private static func checkBytes(_ value: String, _ maximum: Int, _ field: String) throws {
        // Prefix avoids traversing an arbitrarily large rejected string.
        guard value.utf8.prefix(maximum + 1).count <= maximum else { throw RecallSelectionError.limit(field) }
    }

    private static func checkTags(_ tags: [String]) throws {
        guard tags.count <= maximumTags else { throw RecallSelectionError.limit("tags") }
        for tag in tags { try checkBytes(tag, maximumTagBytes, "tag bytes") }
    }

    private static func tagTerms(_ tags: [String]) throws -> Set<[UInt8]> {
        var result = Set<[UInt8]>()
        for tag in tags { result.formUnion(terms(tag)) }
        guard result.count <= maximumTags else { throw RecallSelectionError.limit("tag terms") }
        return result
    }

    private static func terms(_ text: String) -> Set<[UInt8]> {
        var result = Set<[UInt8]>()
        var word: [UInt8] = []
        for byte in text.utf8 {
            switch byte {
            case 65...90: word.append(byte + 32)
            case 97...122, 48...57: word.append(byte)
            default:
                if !word.isEmpty { result.insert(word); word.removeAll(keepingCapacity: true) }
            }
        }
        if !word.isEmpty { result.insert(word) }
        return result
    }

    private static func draw(seed: UInt64, id: String) -> UInt64 {
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for shift in stride(from: 0, to: 64, by: 8) {
            hash = (hash ^ ((seed >> shift) & 255)) &* 0x0000_0100_0000_01b3
        }
        for byte in id.utf8 { hash = (hash ^ UInt64(byte)) &* 0x0000_0100_0000_01b3 }
        return hash % ppm
    }
}

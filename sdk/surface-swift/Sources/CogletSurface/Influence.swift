import Foundation

/// Pure opt-in ranking of an explicitly supplied, already-authorized set. No reader,
/// provider, persistence, prompt injection or authorization is implied by this API.
public enum InfluenceError: Error, Equatable, Sendable {
    case invalid, limit, episodeOrder, unknownEpisode, evicted, notServed
    case revisionMismatch, stale, scoreRange, conflict
}

public struct InfluenceCandidate: Equatable, Sendable {
    public let id: String
    public let revision: UInt64
    public init(id: String, revision: UInt64) { self.id = id; self.revision = revision }
    public static func == (a: Self, b: Self) -> Bool {
        a.id.utf8.elementsEqual(b.id.utf8) && a.revision == b.revision
    }
}

public struct InfluenceRanked: Equatable, Sendable {
    public let candidate: InfluenceCandidate
    public let weightPPM: Int64
}

public enum InfluenceFeedback: Sendable { case applied, duplicate }

/// Value-owned, bounded ledger. Refusals never publish a partial state. IDs are opaque
/// UTF-8, not Swift's normalization-equivalent String identity. Integers match memory's
/// reference: sum * 1000 / (count + 4), with division truncating toward zero.
public struct InfluenceLedger: Sendable {
    public static let maximumIDBytes = 128
    public static let maximumCandidates = 8
    public static let maximumRecords = 2048
    public static let maximumEpisodes = 256
    public static let maximumOutcomes: UInt32 = 1_000_000
    public static let maximumSnapshotBytes = 1_048_576

    private struct Tally: Codable, Sendable {
        let id: String
        var revision: UInt64
        var count: UInt32
        var sum: Int64
    }
    private struct Served: Codable, Sendable {
        let id: String
        let revision: UInt64
        var score: Int32?
        // Explicit nullable score is part of canonical form.
        enum CodingKeys: String, CodingKey { case id, revision, score }
        init(id: String, revision: UInt64, score: Int32?) {
            self.id = id; self.revision = revision; self.score = score
        }
        func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            try c.encode(id, forKey: .id); try c.encode(revision, forKey: .revision)
            try c.encode(score, forKey: .score)
        }
    }
    private struct Episode: Codable, Sendable {
        let number: UInt64
        var served: [Served]
    }
    private struct Snapshot: Codable {
        let version: UInt32
        let lastEpisode: UInt64
        let evictedThrough: UInt64
        let records: [Tally]
        let episodes: [Episode]
    }
    // Hex is an injective UTF-8 key, avoiding Swift String normalization collisions.
    private static func key(_ id: String) -> String {
        id.utf8.map { String(format: "%02x", $0) }.joined()
    }
    private static func less(_ a: String, _ b: String) -> Bool {
        a.utf8.lexicographicallyPrecedes(b.utf8)
    }
    private static func checkID(_ id: String) throws {
        guard !id.isEmpty, id.utf8.count <= maximumIDBytes,
              !id.unicodeScalars.contains(where: { $0.value < 32 || (127...159).contains($0.value) }) else {
            throw InfluenceError.invalid
        }
    }
    private static func weight(_ t: Tally) -> Int64 { t.sum * 1000 / (Int64(t.count) + 4) }
    private var records: [String: Tally] = [:]
    private var episodes: [Episode] = []
    public private(set) var lastEpisode: UInt64 = 0
    public private(set) var evictedThrough: UInt64 = 0
    public var trackedRecords: Int { records.count }
    public var retainedEpisodes: Int { episodes.count }
    public init() {}

    /// Unknown or different revisions have zero weight. Malformed inputs refuse
    /// before key allocation; this lookup does not change the ledger.
    public func weightPPM(id: String, revision: UInt64) throws -> Int64 {
        try Self.checkID(id)
        guard revision != 0 else { throw InfluenceError.invalid }
        guard let t = records[Self.key(id)], t.revision == revision else { return 0 }
        return Self.weight(t)
    }

    public func rank(_ candidates: [InfluenceCandidate]) throws -> [InfluenceRanked] {
        guard candidates.count <= Self.maximumCandidates else { throw InfluenceError.limit }
        var seen: Set<String> = []
        var out: [InfluenceRanked] = []
        for c in candidates {
            try Self.checkID(c.id)
            guard c.revision != 0, seen.insert(Self.key(c.id)).inserted else { throw InfluenceError.invalid }
            out.append(InfluenceRanked(candidate: c, weightPPM: try weightPPM(id: c.id, revision: c.revision)))
        }
        return out.sorted {
            $0.weightPPM == $1.weightPPM ? Self.less($0.candidate.id, $1.candidate.id) : $0.weightPPM > $1.weightPPM
        }
    }

    /// Numbers strictly increase, including after eviction/restoration. Ranking is
    /// computed for the supplied revisions (new revisions start at zero).
    public mutating func serve(episode: UInt64, candidates: [InfluenceCandidate]) throws -> [InfluenceRanked] {
        guard !candidates.isEmpty else { throw InfluenceError.invalid }
        guard episode > lastEpisode else { throw InfluenceError.episodeOrder }
        let ranked = try rank(candidates)
        var next = self
        for c in candidates {
            let k = Self.key(c.id)
            if let old = next.records[k] {
                guard c.revision >= old.revision else { throw InfluenceError.stale }
                if c.revision == old.revision { continue }
            }
            next.records[k] = Tally(id: c.id, revision: c.revision, count: 0, sum: 0)
        }
        next.episodes.append(Episode(number: episode, served: candidates.map {
            Served(id: $0.id, revision: $0.revision, score: nil)
        }.sorted { Self.less($0.id, $1.id) }))
        next.lastEpisode = episode
        if next.episodes.count > Self.maximumEpisodes {
            next.evictedThrough = next.episodes.removeFirst().number
        }
        if next.records.count > Self.maximumRecords {
            let referenced = Set(next.episodes.flatMap { $0.served.map { Self.key($0.id) } })
            next.records = next.records.filter { $0.value.count != 0 || referenced.contains($0.key) }
        }
        guard next.records.count <= Self.maximumRecords else { throw InfluenceError.limit }
        _ = try next.encode()
        self = next
        return ranked
    }

    public mutating func recordOutcome(episode: UInt64, id: String, revision: UInt64,
                                      scorePermille: Int32) throws -> InfluenceFeedback {
        guard (-1000...1000).contains(scorePermille) else { throw InfluenceError.scoreRange }
        try Self.checkID(id)
        guard let e = episodes.firstIndex(where: { $0.number == episode }) else {
            throw episode != 0 && episode <= evictedThrough ? InfluenceError.evicted : InfluenceError.unknownEpisode
        }
        let k = Self.key(id)
        guard let s = episodes[e].served.firstIndex(where: { Self.key($0.id) == k }) else {
            throw InfluenceError.notServed
        }
        let served = episodes[e].served[s]
        guard served.revision == revision else { throw InfluenceError.revisionMismatch }
        if let previous = served.score {
            guard previous == scorePermille else { throw InfluenceError.conflict }
            return .duplicate
        }
        guard var t = records[k], t.revision == revision else { throw InfluenceError.stale }
        guard t.count < Self.maximumOutcomes else { throw InfluenceError.limit }
        var next = self
        t.count += 1; t.sum += Int64(scorePermille)
        next.records[k] = t
        next.episodes[e].served[s].score = scorePermille
        _ = try next.encode()
        self = next
        return .applied
    }

    /// Compact sorted-key JSON, arrays ordered by UTF-8 ID / episode number. This
    /// SDK-local snapshot is not a frozen protocol or the Rust snapshot wire format.
    public func encode() throws -> Data {
        let snapshot = Snapshot(version: 1, lastEpisode: lastEpisode, evictedThrough: evictedThrough,
            records: records.values.sorted { Self.less($0.id, $1.id) }, episodes: episodes)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        // All fields and collection counts are bounded before serialization. The
        // finite worst case is < 2 MiB; the accepted output ceiling is 1 MiB.
        let bytes = try encoder.encode(snapshot)
        guard bytes.count <= Self.maximumSnapshotBytes else { throw InfluenceError.limit }
        return bytes
    }

    /// No generic Codable conformance: restoration cannot bypass validation.
    /// Decode work is byte-bounded first, then all counts, ordering, arithmetic,
    /// references, residual folded outcomes and canonical bytes are validated.
    public static func decode(_ bytes: Data) throws -> Self {
        guard bytes.count <= maximumSnapshotBytes else { throw InfluenceError.limit }
        let s: Snapshot
        do { s = try JSONDecoder().decode(Snapshot.self, from: bytes) }
        catch { throw InfluenceError.invalid }
        guard s.version == 1, s.records.count <= maximumRecords, s.episodes.count <= maximumEpisodes,
              s.evictedThrough <= s.lastEpisode else { throw InfluenceError.invalid }
        var result = Self()
        result.lastEpisode = s.lastEpisode; result.evictedThrough = s.evictedThrough
        var previousID: String?
        for t in s.records {
            try checkID(t.id)
            guard previousID.map({ less($0, t.id) }) ?? true,
                  t.revision != 0, t.count <= maximumOutcomes,
                  (-Int64(t.count) * 1000...Int64(t.count) * 1000).contains(t.sum) else {
                throw InfluenceError.invalid
            }
            result.records[key(t.id)] = t; previousID = t.id
        }
        var retained: [String: (count: UInt32, sum: Int64)] = [:]
        var previous = s.evictedThrough
        for e in s.episodes {
            guard e.number > previous, e.number <= s.lastEpisode,
                  !e.served.isEmpty, e.served.count <= maximumCandidates else { throw InfluenceError.invalid }
            previous = e.number; previousID = nil
            for served in e.served {
                try checkID(served.id)
                let k = key(served.id)
                guard previousID.map({ less($0, served.id) }) ?? true,
                      let t = result.records[k], served.revision != 0, served.revision <= t.revision else {
                    throw InfluenceError.invalid
                }
                previousID = served.id
                if let score = served.score {
                    guard (-1000...1000).contains(score) else { throw InfluenceError.invalid }
                    if t.revision == served.revision {
                        var r = retained[k] ?? (0, 0)
                        r.count += 1; r.sum += Int64(score); retained[k] = r
                    }
                }
            }
        }
        for (k, t) in result.records {
            let r = retained[k] ?? (0, 0)
            guard t.count >= r.count else { throw InfluenceError.invalid }
            let residual = t.count - r.count
            guard UInt64(residual) <= s.evictedThrough,
                  (-Int64(residual) * 1000...Int64(residual) * 1000).contains(t.sum - r.sum) else {
                throw InfluenceError.invalid
            }
        }
        result.episodes = s.episodes
        guard try result.encode() == bytes else { throw InfluenceError.invalid }
        return result
    }

    /// Saturating relevance composition; clamped signed weight, no floating point.
    public static func boostedScore(_ base: UInt64, weightPPM: Int64) -> UInt64 {
        let w = min(1_000_000, max(-1_000_000, weightPPM))
        let factor = UInt64(1_000_000 + w / 2)
        let product = base.multipliedFullWidth(by: factor)
        guard product.high < 1_000_000 else { return UInt64.max }
        return UInt64(1_000_000).dividingFullWidth(product).quotient
    }
}

/// Caller-retained cooldown entry. Identity is the exact UTF-8 ID, not a rendered name.
public struct UnbiddenRecallStamp: Sendable, Equatable {
    public let id: String
    public let lastUnbiddenMS: UInt64

    public init(id: String, lastUnbiddenMS: UInt64) {
        self.id = id
        self.lastUnbiddenMS = lastUnbiddenMS
    }
}

/// A bounded local snapshot, not production persistence or an authorization claim.
/// Keep a separate snapshot per caller/view. Dropping stamps explicitly resets cooldowns.
public struct UnbiddenRecallState: Sendable, Equatable {
    public let clockMS: UInt64
    public let stamps: [UnbiddenRecallStamp]

    public init(clockMS: UInt64 = 0, stamps: [UnbiddenRecallStamp] = []) {
        self.clockMS = clockMS
        self.stamps = stamps
    }
}

public struct UnbiddenRecallProposal: Sendable, Equatable {
    public let hit: RecallSelectionHit?
    public let nextState: UnbiddenRecallState
}

/// Explicit opt-in selection of at most one extra already-authorized record.
/// No ambient reader lookup, provider, I/O, wall clock, authority inference, record
/// mutation or automatic planning-context injection. Text remains opaque data.
///
/// Uses RecallSelection's exact Rust-reference ASCII lexical/tag score, seeded
/// forgetting draw and raw UTF-8 tie order, with score >= 2000. No embeddings.
/// Cooldown is per record in event milliseconds; equality is eligible, zero allows
/// immediate repeat. A successful call (even no hit) proposes a new logical clock.
/// Refusal throws without changing any input. The caller decides whether to retain
/// the proposal and separately whether to put the unchanged selected text in context.
public enum UnbiddenRecall {
    public static let minimumScore: UInt64 = 2000
    public static let maximumStamps = RecallSelection.maximumRecords
    /// Snapshot accounting: 8-byte clock + 4-byte count + (4-byte UTF-8 length,
    /// at most 128 ID bytes, 8-byte time) per stamp. Not a frozen wire format.
    public static let maximumSnapshotBytes = 12 + maximumStamps * (4 + 128 + 8)

    public static func select(
        _ authorizedRecords: [RecallRecord], perception: RecallQuery,
        state: UnbiddenRecallState, cooldownMS: UInt64
    ) throws -> UnbiddenRecallProposal {
        // Query limit is deliberately required to be one: this API never silently
        // truncates an unbounded caller request or interprets zero as opt-in.
        guard perception.limit == 1 else { throw RecallSelectionError.limit("unbidden output") }
        guard state.stamps.count <= maximumStamps else { throw RecallSelectionError.limit("cooldown stamps") }
        guard perception.nowMS >= state.clockMS else { throw RecallSelectionError.clockRegressed }

        var stamps: [[UInt8]: UInt64] = [:]
        var snapshotBytes = 12
        for stamp in state.stamps {
            guard stamp.id.utf8.prefix(RecallSelection.maximumIDBytes + 1).count <= RecallSelection.maximumIDBytes,
                  !stamp.id.isEmpty,
                  !stamp.id.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else {
                throw RecallSelectionError.invalidID
            }
            let key = Array(stamp.id.utf8)
            guard stamps.updateValue(stamp.lastUnbiddenMS, forKey: key) == nil else {
                throw RecallSelectionError.duplicateID
            }
            guard stamp.lastUnbiddenMS <= state.clockMS else { throw RecallSelectionError.clockRegressed }
            snapshotBytes += 12 + key.count
        }
        guard snapshotBytes <= maximumSnapshotBytes else { throw RecallSelectionError.limit("snapshot bytes") }

        // Reuse the existing selector's complete input validation, without ranking.
        // Even suppressed/irrelevant records must satisfy every finite input bound.
        let validation = RecallQuery(text: perception.text, tags: perception.tags,
            nowMS: perception.nowMS, seed: perception.seed, limit: 0,
            forgetfulnessPermille: perception.forgetfulnessPermille)
        _ = try RecallSelection.select(authorizedRecords, query: validation)

        // Preflight worst-case next-state capacity before scoring. Old stamps can
        // outlive a supplied batch; the caller must explicitly prune them to admit
        // new IDs if their union would exceed the snapshot bound.
        var possibleIDs = Set(stamps.keys)
        for record in authorizedRecords { possibleIDs.insert(Array(record.id.utf8)) }
        guard possibleIDs.count <= maximumStamps else { throw RecallSelectionError.limit("snapshot union") }

        let eligible = authorizedRecords.filter { record in
            guard let last = stamps[Array(record.id.utf8)] else { return true }
            return perception.nowMS - last >= cooldownMS
        }
        let best = try RecallSelection.select(eligible, query: perception).first
        let hit = best.flatMap { $0.score >= minimumScore ? $0 : nil }
        if let hit { stamps[Array(hit.record.id.utf8)] = perception.nowMS }
        let nextStamps = stamps.keys.sorted { $0.lexicographicallyPrecedes($1) }.map {
            UnbiddenRecallStamp(id: String(decoding: $0, as: UTF8.self), lastUnbiddenMS: stamps[$0]!)
        }
        return UnbiddenRecallProposal(hit: hit,
            nextState: UnbiddenRecallState(clockMS: perception.nowMS, stamps: nextStamps))
    }
}

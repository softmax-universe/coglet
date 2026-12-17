/// Caller-owned event-time recall initialization and reinforcement. No I/O or clock.
public enum RecallReinforcementError: Error, Sendable, Equatable {
    case limit(String)
    case invalidState
    case duplicateID
    case unknownID
    case clockRegressed
}

public enum RecallMemoryKind: String, Codable, Sendable {
    case episode
    case fact
}

/// Serializable local SDK state, not a wire schema or an authorization assertion.
/// Decoding is not validation: every operation validates the complete input batch.
public struct ReinforcedRecallRecord: Codable, Sendable, Equatable {
    public let id: String
    public let text: String
    public let tags: [String]
    public let kind: RecallMemoryKind
    public let weightPermille: UInt32
    public let pinned: Bool
    public let createdMS: UInt64
    public let lastUsedMS: UInt64
    public let stabilityMS: UInt64
    public let uses: UInt64

    public init(id: String, text: String, tags: [String] = [], kind: RecallMemoryKind,
                weightPermille: UInt32 = 1000, pinned: Bool = false, createdMS: UInt64,
                lastUsedMS: UInt64, stabilityMS: UInt64, uses: UInt64 = 0) {
        self.id = id
        self.text = text
        self.tags = tags
        self.kind = kind
        self.weightPermille = weightPermille
        self.pinned = pinned
        self.createdMS = createdMS
        self.lastUsedMS = lastUsedMS
        self.stabilityMS = stabilityMS
        self.uses = uses
    }

    /// Selection is read-only; only an explicit touch counts as use.
    public var selectionRecord: RecallRecord {
        RecallRecord(id: id, text: text, tags: tags, lastUsedMS: lastUsedMS,
                     stabilityMS: stabilityMS, weightPermille: weightPermille, pinned: pinned)
    }
}

/// Retain this entire value, including the logical clock, between transactions.
/// Caller persistence/serialization and authorization remain outside the helper.
public struct RecallReinforcementBatch: Codable, Sendable, Equatable {
    public let records: [ReinforcedRecallRecord]
    public let logicalTimeMS: UInt64

    public init(records: [ReinforcedRecallRecord] = [], logicalTimeMS: UInt64 = 0) {
        self.records = records
        self.logicalTimeMS = logicalTimeMS
    }
}

/// Bounded opt-in operations on already-authorized caller-owned data only.
/// All operations return new values. A refusal returns no partial state; inputs
/// remain unchanged. Preserve the returned clock even on an empty touch batch.
public enum RecallReinforcement {
    public static let dayMS: UInt64 = 86_400_000
    public static let maximumStabilityMS: UInt64 = 3650 * dayMS
    public static let maximumRecords = 2048
    public static let maximumTouchIDs = 2048

    /// Append a new episode (one day) or fact (four days), scaled by weight/1000
    /// and clamped to [1, ten memory-years]. Creation does not count as use.
    public static func initialize(_ batch: RecallReinforcementBatch, id: String, text: String,
                                  tags: [String] = [], kind: RecallMemoryKind,
                                  weightPermille: UInt32 = 1000, pinned: Bool = false,
                                  nowMS: UInt64) throws -> RecallReinforcementBatch {
        guard batch.records.count < maximumRecords else {
            throw RecallReinforcementError.limit("records")
        }
        try validate(batch, nowMS: nowMS, forgetfulnessPermille: 1000)
        let base = kind == .episode ? dayMS : 4 * dayMS
        let stability = min(maximumStabilityMS, max(1, base * UInt64(weightPermille) / 1000))
        let record = ReinforcedRecallRecord(
            id: id, text: text, tags: tags, kind: kind, weightPermille: weightPermille,
            pinned: pinned, createdMS: nowMS, lastUsedMS: nowMS, stabilityMS: stability)
        let next = RecallReinforcementBatch(records: batch.records + [record], logicalTimeMS: nowMS)
        // Reuse selection's byte/ID/weight/tag profile, including raw UTF-8 identity.
        try validate(next, nowMS: nowMS, forgetfulnessPermille: 1000)
        return next
    }

    /// Transactionally reinforce exactly these IDs, once each, in original record
    /// order. All records are checked, including unused and pinned records.
    /// Growth is floor(s * (1e6 + 15*(1e6-chance)) / 1e6), capped at ten years.
    /// Pinned records have chance=1e6: stability stays fixed, use/time still advance.
    public static func touch(_ batch: RecallReinforcementBatch, ids: [String], nowMS: UInt64,
                             forgetfulnessPermille: UInt32 = 1000) throws -> RecallReinforcementBatch {
        guard ids.count <= maximumTouchIDs else { throw RecallReinforcementError.limit("touch IDs") }
        try validate(batch, nowMS: nowMS, forgetfulnessPermille: forgetfulnessPermille)
        let known = Set(batch.records.map { Array($0.id.utf8) })
        var touched = Set<[UInt8]>()
        for id in ids {
            guard id.utf8.prefix(RecallSelection.maximumIDBytes + 1).count <= RecallSelection.maximumIDBytes,
                  !id.isEmpty,
                  !id.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else {
                throw RecallReinforcementError.invalidState
            }
            let key = Array(id.utf8)
            guard touched.insert(key).inserted else { throw RecallReinforcementError.duplicateID }
            guard known.contains(key) else { throw RecallReinforcementError.unknownID }
        }
        let records = batch.records.map { record in
            guard touched.contains(Array(record.id.utf8)) else { return record }
            let product = (nowMS - record.lastUsedMS).multipliedFullWidth(by: UInt64(forgetfulnessPermille))
            let elapsed = product.high >= 1000 ? UInt64.max : UInt64(1000).dividingFullWidth(product).quotient
            let chance = record.pinned ? RecallSelection.ppm : RecallSelection.chancePPM(
                elapsedMS: elapsed, stabilityMS: record.stabilityMS)
            // Validated stability <= 315360000000; product <= 5.05e18 fits UInt64.
            let grown = record.stabilityMS * (RecallSelection.ppm + 15 * (RecallSelection.ppm - chance))
                / RecallSelection.ppm
            return ReinforcedRecallRecord(
                id: record.id, text: record.text, tags: record.tags, kind: record.kind,
                weightPermille: record.weightPermille, pinned: record.pinned, createdMS: record.createdMS,
                lastUsedMS: nowMS, stabilityMS: min(grown, maximumStabilityMS),
                uses: record.uses == UInt64.max ? UInt64.max : record.uses + 1)
        }
        return RecallReinforcementBatch(records: records, logicalTimeMS: nowMS)
    }

    private static func validate(_ batch: RecallReinforcementBatch, nowMS: UInt64,
                                 forgetfulnessPermille: UInt32) throws {
        guard batch.records.count <= maximumRecords else { throw RecallReinforcementError.limit("records") }
        guard nowMS >= batch.logicalTimeMS else { throw RecallReinforcementError.clockRegressed }
        for record in batch.records {
            guard record.createdMS <= record.lastUsedMS, record.lastUsedMS <= batch.logicalTimeMS,
                  (1...maximumStabilityMS).contains(record.stabilityMS) else {
                throw RecallReinforcementError.invalidState
            }
        }
        _ = try RecallSelection.select(batch.records.map(\.selectionRecord), query: RecallQuery(
            text: "", nowMS: nowMS, seed: 0, limit: 0, forgetfulnessPermille: forgetfulnessPermille))
    }
}

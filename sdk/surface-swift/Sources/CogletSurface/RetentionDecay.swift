/// Refusals never change caller-owned retention state.
public enum RetentionDecayError: Error, Sendable, Equatable {
    case invalidID, textTooLarge, invalidWeight, invalidStability, invalidTime
    case timeRegressed, invalidCapacity, capacityExceeded, duplicateID, unknownID, overflow
}

public enum RetentionKind: Sendable, Equatable { case episode, fact }

/// An opaque record and its local forgetting metadata. Times and stability are in
/// caller-supplied memory-days (event time scaled by forgetfulness, not wall time).
/// This is not RecallRecord's fixed-point millisecond format or a persistence ABI.
public struct RetentionRecord: Sendable, Equatable {
    public let id: String
    public let text: String
    public let pinned: Bool
    public private(set) var stability: Double
    public private(set) var lastUsed: Double

    public init(id: String, text: String, kind: RetentionKind = .episode,
                weight: Double = 1, at time: Double = 0, pinned: Bool = false) throws {
        guard weight.isFinite, weight > 0 else { throw RetentionDecayError.invalidWeight }
        let stability = weight * (kind == .fact ? 4 : 1)
        guard stability.isFinite else { throw RetentionDecayError.overflow }
        try self.init(id: id, text: text, stability: stability, lastUsed: time, pinned: pinned)
    }

    /// Restore explicit metadata without inferring use, reading a clock, or editing text.
    public init(id: String, text: String, stability: Double, lastUsed: Double,
                pinned: Bool = false) throws {
        guard !id.isEmpty, id.utf8.prefix(129).count <= 128 else {
            throw RetentionDecayError.invalidID
        }
        guard text.utf8.prefix(2049).count <= 2048 else { throw RetentionDecayError.textTooLarge }
        guard stability.isFinite, stability > 0 else { throw RetentionDecayError.invalidStability }
        try RetentionDecay.checkTime(lastUsed)
        self.id = id
        self.text = text
        self.stability = stability
        self.lastUsed = lastUsed
        self.pinned = pinned
    }

    public func retention(at time: Double) throws -> Double {
        try RetentionDecay.checkTime(time)
        guard time >= lastUsed else { throw RetentionDecayError.timeRegressed }
        // Validate the time even for a pinned record, but it never fades.
        if pinned { return 1 }
        return try RetentionDecay.retention(elapsed: time - lastUsed, stability: stability)
    }

    /// Explicit use only. Observing retention and sweeping do not count as use.
    public mutating func use(at time: Double) throws {
        let retained = try retention(at: time)
        let next = stability * (1 + 15 * (1 - retained))
        guard next.isFinite, next > 0 else { throw RetentionDecayError.overflow }
        stability = next
        lastUsed = time
    }

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.id.utf8.elementsEqual(rhs.id.utf8) && lhs.text.utf8.elementsEqual(rhs.text.utf8)
            && lhs.pinned == rhs.pinned && lhs.stability == rhs.stability && lhs.lastUsed == rhs.lastUsed
    }
}

/// Pure floating-point utility; no provider, clock, storage, runtime, grants or I/O.
/// Replay the same finite inputs and operations on the same Swift floating-point
/// platform to obtain the same values/order. This is not a cross-engine wire digest.
public enum RetentionDecay {
    public static let fadedBelow = 0.25

    /// FSRS power law. For stability 1, day 10 is ~0.547, not exactly 0.5.
    /// Overflow is refused rather than silently clamped to zero retention.
    public static func retention(elapsed: Double, stability: Double) throws -> Double {
        try checkTime(elapsed)
        guard stability.isFinite, stability > 0 else { throw RetentionDecayError.invalidStability }
        // Divide first to preserve subnormal elapsed/stability pairs. If the
        // ratio overflows, scale first to recover a representable scaled ratio.
        let ratio = elapsed / stability
        let scaled = ratio.isFinite ? (19.0 / 81.0) * ratio
            : ((19.0 / 81.0) * elapsed) / stability
        let base = 1 + scaled
        guard base.isFinite else { throw RetentionDecayError.overflow }
        return 1 / base.squareRoot()
    }

    fileprivate static func checkTime(_ time: Double) throws {
        guard time.isFinite, time >= 0 else { throw RetentionDecayError.invalidTime }
    }
}

/// Bounded value state, preserving insertion order and exact UTF-8 identity/text.
/// At most 2048 records; IDs are nonempty and <=128 bytes, text <=2048 bytes.
/// Capacity and sweep limit are inclusive, including zero. No eviction, deletion,
/// repeat folding, recall ranking, authorization or automatic scheduling occurs.
/// The caller owns the timeline: time may equal but not precede each affected
/// record's last use. Queries do not advance a hidden global time watermark.
///
/// Implements only the forgetting utility slice of idea #382. Runnable usage:
/// `swift test --package-path sdk/surface-swift --filter RetentionDecayTests/testExecutableUsage`
public struct RetentionTable: Sendable, Equatable {
    public static let maximumRecords = 2048
    public let capacity: Int
    public private(set) var records: [RetentionRecord]

    public init(records: [RetentionRecord] = [], capacity: Int = maximumRecords) throws {
        guard (0...Self.maximumRecords).contains(capacity) else { throw RetentionDecayError.invalidCapacity }
        guard records.count <= capacity else { throw RetentionDecayError.capacityExceeded }
        var ids = Set<[UInt8]>()
        for record in records {
            guard ids.insert(Array(record.id.utf8)).inserted else { throw RetentionDecayError.duplicateID }
        }
        self.capacity = capacity
        self.records = records
    }

    public mutating func insert(_ record: RetentionRecord) throws {
        guard !records.contains(where: { $0.id.utf8.elementsEqual(record.id.utf8) }) else {
            throw RetentionDecayError.duplicateID
        }
        guard records.count < capacity else { throw RetentionDecayError.capacityExceeded }
        records.append(record)
    }

    public mutating func use(id: String, at time: Double) throws {
        guard let index = records.firstIndex(where: { $0.id.utf8.elementsEqual(id.utf8) }) else {
            throw RetentionDecayError.unknownID
        }
        // Compute on a copy: even arithmetic overflow cannot partially commit.
        var next = records[index]
        try next.use(at: time)
        records[index] = next
    }

    /// Return at most `limit` IDs strictly below 0.25, in insertion order.
    /// All records are checked, even past the output limit; no partial result on
    /// invalid time/arithmetic. Repeated calls return the same IDs without deleting.
    public func sweep(at time: Double, limit: Int) throws -> [String] {
        guard (0...capacity).contains(limit) else { throw RetentionDecayError.invalidCapacity }
        try RetentionDecay.checkTime(time)
        var result: [String] = []
        for record in records {
            let retained = try record.retention(at: time)
            if retained < RetentionDecay.fadedBelow, result.count < limit {
                result.append(record.id)
            }
        }
        return result
    }
}

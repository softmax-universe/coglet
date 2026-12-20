/// Local last-seen refusals. Every refusal leaves rows and sequence unchanged.
public enum LastSeenError: Error, Sendable, Equatable {
    case invalidReader
    case invalidEntity
    case stateTooLarge
    case capacityExceeded
    case staleSequence
    case batchTooLarge
    case duplicatePair
    case outputTooLarge
}

/// One explicit batch input; nil state means absence, not an omitted observation.
public struct LastSeenObservation: Sendable {
    public let reader: String
    public let entity: String
    public let state: String?
    public let sequence: UInt64

    public init(reader: String, entity: String, state: String?, sequence: UInt64) {
        self.reader = reader
        self.entity = entity
        self.state = state
        self.sequence = sequence
    }
}

/// Inclusive batch output limits. Zero permits only silent observations.
/// Text bytes count reader + entity + was + present now UTF-8, not serialization.
/// Negative limits and limits above the table's hard maxima are refused.
public struct LastSeenOutputLimits: Sendable {
    public let changes: Int
    public let textBytes: Int

    public init(changes: Int = LastSeenTable.maximumBatchObservations,
                textBytes: Int = LastSeenTable.maximumBatchOutputBytes) {
        self.changes = changes
        self.textBytes = textBytes
    }
}

/// One change witnessed by exactly one reader; nil `now` means disappearance.
/// Strings are opaque UTF-8 values, not generated prose or output-safe markup.
public struct LastSeenChange: Sendable, Equatable {
    public let reader: String
    public let entity: String
    public let was: String
    public let now: String?
    public let sequence: UInt64

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.reader.utf8.elementsEqual(rhs.reader.utf8)
            && lhs.entity.utf8.elementsEqual(rhs.entity.utf8)
            && lhs.was.utf8.elementsEqual(rhs.was.utf8)
            && lhs.now.map { Array($0.utf8) } == rhs.now.map { Array($0.utf8) }
            && lhs.sequence == rhs.sequence
    }
}

/// A retained present row. Snapshot order is reader bytes, then entity bytes.
public struct LastSeenEntry: Sendable, Equatable {
    public let reader: String
    public let entity: String
    public let state: String

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.reader.utf8.elementsEqual(rhs.reader.utf8)
            && lhs.entity.utf8.elementsEqual(rhs.entity.utf8)
            && lhs.state.utf8.elementsEqual(rhs.state.utf8)
    }
}

/// Bounded caller-owned value state, independent of transports and persistence.
/// This observes only explicit inputs: it infers no knowledge, membership, grants
/// or authorization. No clock, provider, prose generation or I/O is involved.
///
/// Reader/entity IDs are nonempty and at most 128 UTF-8 bytes each. Present state
/// is at most 2048 UTF-8 bytes; empty state is distinct from absence. At most 4096
/// (reader, entity) rows are retained across all readers. Bounds are inclusive.
/// Matching is exact UTF-8, without normalization, trimming or case folding.
///
/// The caller supplies one strictly increasing logical sequence for the whole
/// table, not one sequence per reader. The first may be zero. Repeated or older
/// sequences refuse, including after disappearance. Every successful observation
/// advances this single watermark, even unchanged or unknown-absent inputs. A
/// terminal UInt64.max sequence is accepted without overflow; start a new table
/// for a new timeline. There are no unbounded per-reader tombstones.
///
/// First presence establishes a silent baseline. An unchanged observation emits
/// nothing; a changed state emits once and replaces that baseline. Disappearance
/// emits once and removes the row, freeing capacity. Unknown/repeated absence is
/// silent; reappearance establishes a fresh silent baseline. All validation is
/// completed before either rows or sequence mutate. Value copies are independent.
///
/// Executable usage: `LastSeenTests.testExecutableUsage`.
/// This implements only the last-seen slice of idea #382, not recall/forgetting.
public struct LastSeenTable: Sendable, Equatable {
    public static let maximumIDBytes = 128
    public static let maximumStateBytes = 2048
    public static let maximumEntries = 4096
    public static let maximumBatchObservations = 256
    public static let maximumBatchOutputBytes = maximumBatchObservations
        * (2 * maximumIDBytes + 2 * maximumStateBytes)

    private struct Key: Hashable, Sendable {
        let reader: [UInt8]
        let entity: [UInt8]
    }

    private var rows: [Key: [UInt8]] = [:]
    public private(set) var lastSequence: UInt64?

    public init() {}

    public var count: Int { rows.count }

    /// Deterministic byte-ordered snapshot, not a persistence format or authority.
    public var entries: [LastSeenEntry] {
        rows.keys.sorted {
            if $0.reader != $1.reader {
                return $0.reader.lexicographicallyPrecedes($1.reader)
            }
            return $0.entity.lexicographicallyPrecedes($1.entity)
        }.map { key in
            LastSeenEntry(reader: String(decoding: key.reader, as: UTF8.self),
                          entity: String(decoding: key.entity, as: UTF8.self),
                          state: String(decoding: rows[key]!, as: UTF8.self))
        }
    }

    /// Atomically observe up to 256 explicit pairs in input order. Each pair may
    /// occur only once (exact UTF-8 identity); different readers remain isolated.
    /// Each input supplies its own globally increasing sequence, including silent
    /// inputs. Empty batches consume nothing; omitted entities remain unchanged.
    /// Output is reader-labelled and ordered like the emitting inputs. All limits
    /// are inclusive. Staging is bounded by the existing table and batch maxima;
    /// rows and watermark commit together only after every output check succeeds.
    @discardableResult
    public mutating func observeBatch(
        _ observations: [LastSeenObservation],
        limits: LastSeenOutputLimits = LastSeenOutputLimits()
    ) throws -> [LastSeenChange] {
        guard observations.count <= Self.maximumBatchObservations else {
            throw LastSeenError.batchTooLarge
        }
        guard (0...Self.maximumBatchObservations).contains(limits.changes),
              (0...Self.maximumBatchOutputBytes).contains(limits.textBytes) else {
            throw LastSeenError.outputTooLarge
        }
        var staged = self
        var pairs: Set<Key> = []
        var changes: [LastSeenChange] = []
        var textBytes = 0
        for observation in observations {
            // Validate/count before allocating byte keys, including on refusals.
            // observe retains the single-observation validation and sequence rules.
            let change = try staged.observe(
                reader: observation.reader, entity: observation.entity,
                state: observation.state, sequence: observation.sequence)
            let key = Key(reader: Array(observation.reader.utf8),
                          entity: Array(observation.entity.utf8))
            guard pairs.insert(key).inserted else { throw LastSeenError.duplicatePair }
            if let change {
                // Per-field and batch bounds above make this sum safely fit Int.
                textBytes += change.reader.utf8.count + change.entity.utf8.count
                    + change.was.utf8.count + (change.now?.utf8.count ?? 0)
                guard changes.count < limits.changes, textBytes <= limits.textBytes else {
                    throw LastSeenError.outputTooLarge
                }
                changes.append(change)
            }
        }
        self = staged
        return changes
    }

    /// Observe exactly one explicit reader/entity pair at a recorded sequence.
    /// Throws rather than evicting, truncating, wrapping or partially updating.
    @discardableResult
    public mutating func observe(
        reader: String, entity: String, state: String?, sequence: UInt64
    ) throws -> LastSeenChange? {
        // Count before copying to keep over-limit input handling bounded too.
        guard !reader.isEmpty, reader.utf8.count <= Self.maximumIDBytes else {
            throw LastSeenError.invalidReader
        }
        guard !entity.isEmpty, entity.utf8.count <= Self.maximumIDBytes else {
            throw LastSeenError.invalidEntity
        }
        if let state, state.utf8.count > Self.maximumStateBytes {
            throw LastSeenError.stateTooLarge
        }
        if let lastSequence, sequence <= lastSequence {
            throw LastSeenError.staleSequence
        }
        let key = Key(reader: Array(reader.utf8), entity: Array(entity.utf8))
        let prior = rows[key]
        if prior == nil, state != nil, rows.count >= Self.maximumEntries {
            throw LastSeenError.capacityExceeded
        }
        let next = state.map { Array($0.utf8) }
        // All refusal paths are above this commit point.
        lastSequence = sequence
        rows[key] = next
        guard let prior, prior != next else { return nil }
        return LastSeenChange(reader: reader, entity: entity,
                              was: String(decoding: prior, as: UTF8.self),
                              now: state, sequence: sequence)
    }
}

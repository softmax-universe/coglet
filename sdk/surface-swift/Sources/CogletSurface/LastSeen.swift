/// Local last-seen refusals. Every refusal leaves rows and sequence unchanged.
public enum LastSeenError: Error, Sendable, Equatable {
    case invalidReader
    case invalidEntity
    case stateTooLarge
    case capacityExceeded
    case staleSequence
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

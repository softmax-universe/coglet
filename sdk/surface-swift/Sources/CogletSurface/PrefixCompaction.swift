import Foundation

/// Local value errors. Refused operations never advance time or change staged work.
public enum PrefixCompactionError: Error, Equatable, Sendable {
    case clockRegressed
    case invalid(String)
    case limit(String)
    case wrongBinding
}

/// Counts in one caller-selected unit; no token estimation is performed here.
public struct PrefixOccupancy: Equatable, Sendable {
    public let used: UInt64
    public let capacity: UInt64

    public init(used: UInt64, capacity: UInt64) {
        self.used = used
        self.capacity = capacity
    }
}

/// Exact input for an externally produced summary. Equality is UTF-8 byte equality,
/// not Swift's canonically equivalent String equality. Generation prevents replay
/// even when a replacement happens to leave the prefix bytes unchanged.
public struct PrefixBinding: Codable, Equatable, Sendable {
    public let generation: UInt64
    public let prefix: String
    public let cutBytes: Int

    fileprivate init(generation: UInt64, prefix: String, cutBytes: Int) {
        self.generation = generation
        self.prefix = prefix
        self.cutBytes = cutBytes
    }

    public var input: String {
        String(decoding: prefix.utf8.prefix(cutBytes), as: UTF8.self)
    }

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.generation == rhs.generation && lhs.cutBytes == rhs.cutBytes
            && lhs.prefix.utf8.elementsEqual(rhs.prefix.utf8)
    }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case generation, prefix, cutBytes
    }

    public init(from decoder: Decoder) throws {
        try rejectUnknownKeys(decoder, allowed: CodingKeys.allCases.map(\.rawValue))
        let c = try decoder.container(keyedBy: CodingKeys.self)
        generation = try c.decode(UInt64.self, forKey: .generation)
        prefix = try c.decode(String.self, forKey: .prefix)
        cutBytes = try c.decode(Int.self, forKey: .cutBytes)
        try PrefixController.validateCut(prefix, cutBytes)
    }
}

/// Produced by the caller elsewhere. This type installs no summarizer or fallback.
public struct PrefixSummary: Codable, Equatable, Sendable {
    public let binding: PrefixBinding
    public let text: String

    public init(binding: PrefixBinding, text: String) throws {
        self.binding = binding
        self.text = text
        try validate()
    }

    fileprivate func validate() throws {
        try PrefixController.validateCut(binding.prefix, binding.cutBytes)
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw PrefixCompactionError.invalid("empty summary")
        }
        guard text.utf8.count <= PrefixController.maxSummaryBytes,
              text.unicodeScalars.count <= PrefixController.maxSummaryScalars else {
            throw PrefixCompactionError.limit("summary")
        }
    }

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.binding == rhs.binding && lhs.text.utf8.elementsEqual(rhs.text.utf8)
    }

    private enum CodingKeys: String, CodingKey, CaseIterable { case binding, text }

    public init(from decoder: Decoder) throws {
        try rejectUnknownKeys(decoder, allowed: CodingKeys.allCases.map(\.rawValue))
        let c = try decoder.container(keyedBy: CodingKeys.self)
        binding = try c.decode(PrefixBinding.self, forKey: .binding)
        text = try c.decode(String.self, forKey: .text)
        try validate()
    }
}

public enum PrefixDecision: Equatable, Sendable {
    case preserved
    /// Eligible but no summary exists. This is not permission to submit an
    /// oversized prompt; the caller decides what to do next.
    case needsSummary
    /// One staged job was consumed, exactly once.
    case activated
}

/// Opt-in, caller-owned prefix compaction. No provider, wall clock, persistence,
/// prompt integration, keepalive, authority, or cache-hit inference is installed.
/// Expiry and occupancy are trusted caller observations, not independently verified.
/// Persist via Codable alongside the caller's prompt state; decoding validates the
/// entire snapshot before returning a usable controller. Snapshots are not authenticated.
public struct PrefixController: Codable, Equatable, Sendable {
    public static let maxPrefixBytes = 192 * 1024
    public static let maxSummaryBytes = 16 * 1024
    public static let maxSummaryScalars = 6000

    public private(set) var prefix: String
    public private(set) var cutBytes: Int
    public private(set) var generation: UInt64
    public private(set) var lastMilliseconds: UInt64
    public private(set) var expiresMilliseconds: UInt64
    public let hardCeilingBasisPoints: UInt16
    public private(set) var staged: PrefixSummary?

    /// The cut is a positive UTF-8 scalar boundary, not a Character offset.
    /// Ceiling is inclusive and in 1...10000 basis points (9000 means 90%).
    public init(prefix: String, cutBytes: Int, nowMilliseconds: UInt64,
                trustedExpiresMilliseconds: UInt64, hardCeilingBasisPoints: UInt16) throws {
        self.prefix = prefix
        self.cutBytes = cutBytes
        self.generation = 0
        self.lastMilliseconds = nowMilliseconds
        self.expiresMilliseconds = trustedExpiresMilliseconds
        self.hardCeilingBasisPoints = hardCeilingBasisPoints
        self.staged = nil
        try validate()
    }

    public var binding: PrefixBinding {
        PrefixBinding(generation: generation, prefix: prefix, cutBytes: cutBytes)
    }

    fileprivate static func validateCut(_ prefix: String, _ cut: Int) throws {
        let bytes = Array(prefix.utf8)
        guard bytes.count <= maxPrefixBytes else { throw PrefixCompactionError.limit("prefix") }
        guard cut > 0, cut <= bytes.count,
              cut == bytes.count || bytes[cut] & 0xC0 != 0x80 else {
            throw PrefixCompactionError.invalid("cut")
        }
    }

    private func validate() throws {
        try Self.validateCut(prefix, cutBytes)
        guard (1...10000).contains(hardCeilingBasisPoints) else {
            throw PrefixCompactionError.invalid("hard ceiling")
        }
        if let staged { try validateSummary(staged) }
    }

    private func checkClock(_ now: UInt64) throws {
        guard now >= lastMilliseconds else { throw PrefixCompactionError.clockRegressed }
    }

    private func validateSummary(_ summary: PrefixSummary) throws {
        try summary.validate()
        guard summary.binding == binding else { throw PrefixCompactionError.wrongBinding }
        guard summary.text.utf8.count + prefix.utf8.count - cutBytes <= Self.maxPrefixBytes else {
            throw PrefixCompactionError.limit("compacted prefix")
        }
        guard generation < UInt64.max else { throw PrefixCompactionError.limit("generation") }
    }

    /// Stage only, including after expiry. A second job is refused, never replaced.
    public mutating func stage(nowMilliseconds: UInt64, summary: PrefixSummary) throws {
        try checkClock(nowMilliseconds)
        try validateSummary(summary)
        guard staged == nil else { throw PrefixCompactionError.invalid("already staged") }
        staged = summary
        lastMilliseconds = nowMilliseconds
    }

    /// Update the caller-trusted lifetime without discarding work or changing bytes.
    public mutating func setExpiry(nowMilliseconds: UInt64, trustedExpiresMilliseconds: UInt64) throws {
        try checkClock(nowMilliseconds)
        expiresMilliseconds = trustedExpiresMilliseconds
        lastMilliseconds = nowMilliseconds
    }

    /// At now >= expiry OR used/capacity >= ceiling/10000, replace exactly the cut.
    /// Full-width products avoid overflow or floating-point rounding at UInt64 limits.
    /// Read `prefix` afterwards to assemble the caller's current volatile tail separately.
    public mutating func observe(nowMilliseconds: UInt64, occupancy: PrefixOccupancy) throws -> PrefixDecision {
        try checkClock(nowMilliseconds)
        guard occupancy.capacity > 0, occupancy.used <= occupancy.capacity else {
            throw PrefixCompactionError.invalid("occupancy")
        }
        let used = occupancy.used.multipliedFullWidth(by: 10000)
        let ceiling = occupancy.capacity.multipliedFullWidth(by: UInt64(hardCeilingBasisPoints))
        let atCeiling = used.high > ceiling.high || (used.high == ceiling.high && used.low >= ceiling.low)
        let decision: PrefixDecision
        if nowMilliseconds < expiresMilliseconds && !atCeiling {
            decision = .preserved
        } else if let summary = staged {
            // Validated at stage/restore; all mutations follow all possible refusals.
            prefix = summary.text + String(decoding: prefix.utf8.dropFirst(cutBytes), as: UTF8.self)
            cutBytes = summary.text.utf8.count
            generation += 1
            staged = nil
            decision = .activated
        } else {
            decision = .needsSummary
        }
        lastMilliseconds = nowMilliseconds
        return decision
    }

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.binding == rhs.binding && lhs.lastMilliseconds == rhs.lastMilliseconds
            && lhs.expiresMilliseconds == rhs.expiresMilliseconds
            && lhs.hardCeilingBasisPoints == rhs.hardCeilingBasisPoints && lhs.staged == rhs.staged
    }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case prefix, cutBytes, generation, lastMilliseconds, expiresMilliseconds, hardCeilingBasisPoints, staged
    }

    public init(from decoder: Decoder) throws {
        try rejectUnknownKeys(decoder, allowed: CodingKeys.allCases.map(\.rawValue))
        let c = try decoder.container(keyedBy: CodingKeys.self)
        prefix = try c.decode(String.self, forKey: .prefix)
        cutBytes = try c.decode(Int.self, forKey: .cutBytes)
        generation = try c.decode(UInt64.self, forKey: .generation)
        lastMilliseconds = try c.decode(UInt64.self, forKey: .lastMilliseconds)
        expiresMilliseconds = try c.decode(UInt64.self, forKey: .expiresMilliseconds)
        hardCeilingBasisPoints = try c.decode(UInt16.self, forKey: .hardCeilingBasisPoints)
        // Require the field, even for nil; missing state must not silently discard a job.
        guard c.contains(.staged) else { throw PrefixCompactionError.invalid("missing staged") }
        staged = try c.decodeIfPresent(PrefixSummary.self, forKey: .staged)
        try validate()
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(prefix, forKey: .prefix)
        try c.encode(cutBytes, forKey: .cutBytes)
        try c.encode(generation, forKey: .generation)
        try c.encode(lastMilliseconds, forKey: .lastMilliseconds)
        try c.encode(expiresMilliseconds, forKey: .expiresMilliseconds)
        try c.encode(hardCeilingBasisPoints, forKey: .hardCeilingBasisPoints)
        try c.encode(staged, forKey: .staged)
    }
}

private struct PrefixSnapshotKey: CodingKey {
    let stringValue: String
    let intValue: Int? = nil
    init?(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { return nil }
}

private func rejectUnknownKeys(_ decoder: Decoder, allowed: [String]) throws {
    let c = try decoder.container(keyedBy: PrefixSnapshotKey.self)
    guard c.allKeys.allSatisfy({ allowed.contains($0.stringValue) }) else {
        throw PrefixCompactionError.invalid("unknown snapshot field")
    }
}

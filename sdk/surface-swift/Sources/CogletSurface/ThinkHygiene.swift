import Foundation

public enum ThinkRefusal: Error, Equatable, Sendable {
    case duplicateTool, limit, invalidCall, budget, stopped
}

public enum ThinkReplyDecision: Equatable, Sendable { case proceed, stop }

/// Empty recall is a result to report, not an absent message or implicit success.
public enum ThinkRecall<Element> {
    case found([Element])
    case foundNothing

    public var message: String? {
        if case .foundNothing = self { return "Recall found nothing." }
        return nil
    }
}

/// Opt-in, caller-owned state for ONE think, across all tool and repair turns.
/// No Session attachment, dispatch, clock, provider, or serialization is involved.
/// Construct a new value only for a genuinely new think, never to retry a refusal.
/// Copying this value forks its history; keep a single authoritative value per think.
///
/// Call `admitTool` BEFORE execution. Successful admission reserves even a failed or
/// possibly-entered execution; refusal must not dispatch. Every thrown refusal leaves
/// budget, history and stop state unchanged. There is no eviction or reset operation.
public struct ThinkHygiene: Sendable {
    public static let maxCallBytes = 4096
    public static let maxCalls = 64
    public static let maxHistoryBytes = 32 * 1024
    public static let maxNodes = 512
    public static let maxDepth = 16
    public static let maxReplyBytes = 4096
    public static let maxRepeatBytes = 32
    public static let repeatCount = 3

    public let workLimit: UInt64
    public private(set) var usedWork: UInt64 = 0
    public private(set) var historyBytes = 0
    public private(set) var stopped = false
    private var calls: [Data] = []
    public var callCount: Int { calls.count }

    public init(workLimit: UInt64) { self.workLimit = workLimit }

    /// Deterministic caller-supplied work, sharing the same budget as all operations.
    public mutating func chargeThinking(_ units: UInt64) throws {
        try requireRunning()
        try charge(units)
    }

    /// Exact tool UTF-8 plus integer-only JSON arguments. Uses WatchValue as an
    /// already-decoded value, not the watch evaluator. Parsing is caller-owned.
    /// Object keys sort recursively by UTF-8; duplicate byte-identical keys are
    /// invalid. Array order, types and Unicode spellings remain distinct. Positive
    /// signed/unsigned integers denote the same JSON integer. Floats are unsupported.
    /// Private length-framed canonical bytes are an identity key, NOT a wire format.
    /// Work charged on admission: canonical key byte count + 1.
    public mutating func admitTool(_ tool: String, arguments: WatchValue) throws {
        try requireRunning()
        guard !tool.isEmpty else { throw ThinkRefusal.invalidCall }
        var encoder = CallKey()
        try encoder.text(tool, tag: 0x74)
        try encoder.value(arguments, depth: 0)
        let key = Data(encoder.bytes)
        guard !calls.contains(key) else { throw ThinkRefusal.duplicateTool }
        guard calls.count < Self.maxCalls,
              key.count <= Self.maxHistoryBytes - historyBytes else { throw ThinkRefusal.limit }
        try charge(UInt64(key.count) + 1)
        calls.append(key)
        historyBytes += key.count
    }

    /// At most maxNodes results; one work unit per result plus one for recall.
    /// Results remain caller data and are never retained in admission history.
    public mutating func recall<Element>(_ results: [Element]) throws -> ThinkRecall<Element> {
        try requireRunning()
        guard results.count <= Self.maxNodes else { throw ThinkRefusal.limit }
        try charge(UInt64(results.count) + 1)
        return results.isEmpty ? .foundNothing : .found(results)
    }

    /// Inspect the ENTIRE accumulated streaming reply, not just the newest chunk.
    /// Withhold output until checked; honor stop by cancelling further generation.
    /// Any exact UTF-8 run of 1...32 bytes repeated contiguously three times stops.
    /// No trimming/normalization. A stop is a successful, latched terminal decision.
    /// Charges a fixed worst-case scan bound (bytes * 32 * 3 + 1) before scanning.
    public mutating func checkReply(_ accumulated: String) throws -> ThinkReplyDecision {
        try requireRunning()
        let bytes = Array(accumulated.utf8.prefix(Self.maxReplyBytes + 1))
        guard bytes.count <= Self.maxReplyBytes else { throw ThinkRefusal.limit }
        try charge(UInt64(bytes.count * Self.maxRepeatBytes * Self.repeatCount + 1))
        for start in bytes.indices where bytes[start] & 0xc0 != 0x80 {
            let largest = min(Self.maxRepeatBytes, (bytes.count - start) / Self.repeatCount)
            guard largest > 0 else { continue }
            for width in 1...largest {
                // Only whole UTF-8 scalar runs count, never fragments of a scalar.
                guard bytes[start + width] & 0xc0 != 0x80 else { continue }
                let run = bytes[start..<start + width]
                if run.elementsEqual(bytes[start + width..<start + 2 * width]),
                   run.elementsEqual(bytes[start + 2 * width..<start + 3 * width]) {
                    stopped = true
                    return .stop
                }
            }
        }
        return .proceed
    }

    private func requireRunning() throws {
        if stopped { throw ThinkRefusal.stopped }
    }

    private mutating func charge(_ units: UInt64) throws {
        guard units <= workLimit - usedWork else { throw ThinkRefusal.budget }
        usedWork += units
    }
}

/// Bounded typed framing avoids Foundation number coercion and String's Unicode
/// equivalence. All allocations/traversal are bounded before sorting or recursion.
private struct CallKey {
    var bytes: [UInt8] = []
    var nodes = 0

    mutating func append(_ part: [UInt8]) throws {
        guard part.count <= ThinkHygiene.maxCallBytes - bytes.count else { throw ThinkRefusal.limit }
        bytes.append(contentsOf: part)
    }

    mutating func text(_ text: String, tag: UInt8) throws {
        let raw = Array(text.utf8.prefix(ThinkHygiene.maxCallBytes + 1))
        guard raw.count <= ThinkHygiene.maxCallBytes else { throw ThinkRefusal.limit }
        try append([tag, UInt8(raw.count >> 8), UInt8(raw.count & 255)])
        try append(raw)
    }

    mutating func value(_ value: WatchValue, depth: Int) throws {
        guard depth <= ThinkHygiene.maxDepth, nodes < ThinkHygiene.maxNodes else {
            throw ThinkRefusal.limit
        }
        nodes += 1
        switch value {
        case .null: try append([0x6e])
        case .bool(let b): try append([b ? 0x79 : 0x66])
        case .integer(let n) where n < 0: try text(String(n), tag: 0x69)
        case .integer(let n): try text(String(n), tag: 0x75)
        case .unsigned(let n): try text(String(n), tag: 0x75)
        case .string(let s): try text(s, tag: 0x73)
        case .array(let items):
            guard items.count <= ThinkHygiene.maxNodes else { throw ThinkRefusal.limit }
            try append([0x61])
            for item in items { try self.value(item, depth: depth + 1) }
            try append([0x65])
        case .object(let fields):
            guard fields.count <= ThinkHygiene.maxNodes else { throw ThinkRefusal.limit }
            // Bound total key bytes before allocating/sorting the key index.
            var keyed: [(Data, WatchValue)] = []
            var keyBytes = 0
            for field in fields {
                let key = Data(field.name.utf8.prefix(ThinkHygiene.maxCallBytes + 1))
                guard key.count <= ThinkHygiene.maxCallBytes - keyBytes else { throw ThinkRefusal.limit }
                keyBytes += key.count
                keyed.append((key, field.value))
            }
            keyed.sort { $0.0.lexicographicallyPrecedes($1.0) }
            try append([0x6f])
            var previous: Data?
            for (key, item) in keyed {
                guard previous != key else { throw ThinkRefusal.invalidCall }
                previous = key
                try append([0x6b, UInt8(key.count >> 8), UInt8(key.count & 255)])
                try append(Array(key))
                try self.value(item, depth: depth + 1)
            }
            try append([0x65])
        }
    }
}

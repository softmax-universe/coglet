/// Metadata for one caller-owned transcript batch. No transcript text is stored.
public struct RunCompactionBatch: Sendable {
    public let runID: String
    /// Opaque caller metadata; selection neither sorts nor validates sequence order.
    public let seq: UInt64
    public let cost: UInt32

    public init(runID: String, seq: UInt64, cost: UInt32) {
        self.runID = runID
        self.seq = seq
        self.cost = cost
    }
}

public enum RunCompactionError: Error, Sendable, Equatable {
    case invalidRunsKept
    case tooManyBatches
    case invalidRunID
    case interleavedRunID
}

/// Opt-in, pure whole-run suffix selection, matching Rust diary::select_cut.
/// Caller-provided IDs/costs confer no authority. This API does not summarize,
/// rewrite, persist, or send any transcript, and changes no runtime defaults.
public enum RunCompaction {
    public static let maximumBatches = 8192
    public static let maximumIDBytes = 128

    /// Returns the first retained batch index: discard candidate [0, cut), retain
    /// [cut, count). Empty input returns 0. The newest run is always kept whole,
    /// even above budget. Older contiguous runs are added newest-first until the
    /// run limit or budget would be exceeded; runs are never skipped or split.
    ///
    /// All input is validated before selection, including the discarded prefix.
    /// IDs use exact UTF-8 equality (no Unicode normalization), must be 1...128
    /// bytes, and cannot contain Unicode Cc controls. A run cannot reappear after
    /// another run begins. seq is a u64 and cost a u32, as in Rust; zero cost and
    /// arbitrary/repeated sequence values are valid. runsKept must be positive.
    public static func selectCut(
        _ batches: [RunCompactionBatch], runsKept: UInt, budget: UInt64
    ) throws -> Int {
        guard runsKept > 0 else { throw RunCompactionError.invalidRunsKept }
        guard batches.count <= maximumBatches else { throw RunCompactionError.tooManyBatches }
        var starts: [Int] = []
        var seen: Set<[UInt8]> = []
        var previous: [UInt8]? = nil
        for (index, batch) in batches.enumerated() {
            // Bound before allocating the key, even for very large caller strings.
            guard !batch.runID.isEmpty,
                  batch.runID.utf8.prefix(maximumIDBytes + 1).count <= maximumIDBytes,
                  !batch.runID.unicodeScalars.contains(where: {
                      $0.value <= 0x1f || (0x7f...0x9f).contains($0.value)
                  }) else { throw RunCompactionError.invalidRunID }
            let key = Array(batch.runID.utf8)
            if previous != key {
                guard seen.insert(key).inserted else { throw RunCompactionError.interleavedRunID }
                starts.append(index)
            }
            previous = key
        }

        var end = batches.count
        var kept: UInt = 0
        var cost: UInt64 = 0
        for start in starts.reversed() {
            // At most 8192 * UInt32.max: both group and total fit UInt64.
            let group = batches[start..<end].reduce(UInt64(0)) { $0 + UInt64($1.cost) }
            if kept == runsKept || (kept > 0 && cost + group > budget) {
                return end
            }
            kept += 1
            cost += group
            end = start
        }
        return 0
    }
}

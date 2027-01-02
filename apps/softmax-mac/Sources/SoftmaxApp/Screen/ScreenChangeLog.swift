import Foundation

/// One hash per tile of a small frame. Only hashes are kept, never pixels.
public enum ScreenTileHash {
    public static let columns = 16
    public static let rows = 10

    /// FNV-1a over each tile of a 32-bit pixel buffer. The low bits are dropped, so that
    /// dithering and compression noise do not count as change. Empty when the buffer is too small.
    public static func hashes(_ pixels: UnsafeRawBufferPointer, width: Int, height: Int, bytesPerRow: Int) -> [UInt64] {
        guard width >= columns, height >= rows, bytesPerRow >= width * 4,
              pixels.count >= bytesPerRow * (height - 1) + width * 4 else { return [] }
        var result = [UInt64](repeating: 0xcbf2_9ce4_8422_2325, count: columns * rows)
        for y in 0..<height {
            let tileRow = y * rows / height * columns
            for x in 0..<width {
                let tile = tileRow + x * columns / width
                let offset = y * bytesPerRow + x * 4
                for channel in 0..<3 {
                    result[tile] = (result[tile] ^ UInt64(pixels[offset + channel] >> 3)) &* 0x0000_0100_0000_01b3
                }
            }
        }
        return result
    }
}

/// A bounded, in-memory record of what changed on the screen and which app was in front.
public struct ScreenChangeLog: Sendable {
    public struct Change: Sendable, Equatable {
        public var at: TimeInterval
        public var tiles: Set<Int>
        public let app: String
        public let title: String

        /// The box around the changed tiles, in percent of the display.
        public var box: (x: Int, y: Int, width: Int, height: Int) {
            let columns = tiles.map { $0 % ScreenTileHash.columns }, rows = tiles.map { $0 / ScreenTileHash.columns }
            guard let left = columns.min(), let right = columns.max(), let top = rows.min(), let bottom = rows.max() else {
                return (0, 0, 0, 0)
            }
            let x = left * 100 / ScreenTileHash.columns, y = top * 100 / ScreenTileHash.rows
            return (x, y, (right + 1) * 100 / ScreenTileHash.columns - x, (bottom + 1) * 100 / ScreenTileHash.rows - y)
        }
    }

    public static let capacity = 120
    public static let keptFor: TimeInterval = 600
    /// Changes closer together than this, in the same window, are one change (a video, typing).
    public static let joinedWithin: TimeInterval = 1
    /// Nothing counts before a look at the screen this much later finds no private window.
    /// A window may get its private title late, and a frame may arrive after its window closed.
    public static let settledAfter: TimeInterval = 1

    /// A window that came to the front (no hashes), or a frame.
    private struct Seen: Sendable {
        let at: TimeInterval
        let app: String
        let title: String
        let hashes: [UInt64]?
    }

    public private(set) var changes: [Change] = []
    /// The only way into `changes`.
    private var held: [Seen] = []
    private var previous: [UInt64] = []
    private var front: (app: String, title: String) = ("", "")
    private var hiddenAt = -TimeInterval.infinity
    /// A private window is in front. Frames are not even held until another one is.
    private var isPrivate = false

    public init() {}

    private func isClear(at: TimeInterval) -> Bool { at - hiddenAt >= Self.settledAfter }

    /// The app and window in front. A private one is passed as `nil`: nothing about it is kept.
    public mutating func setFront(_ value: (app: String, title: String)?, at: TimeInterval) {
        isPrivate = value == nil
        guard let value else { return check(at: at, hidden: true) }
        // Not noted so soon after a private window, so that the next look notes it.
        guard isClear(at: at), value.app != front.app || value.title != front.title else { return }
        front = value
        held.append(Seen(at: at, app: value.app, title: value.title, hashes: nil))
    }

    /// Says whether a private window is on screen now. If one is, all that is still held is
    /// dropped. If none is, what was held long enough is recorded.
    public mutating func check(at: TimeInterval, hidden: Bool) {
        expire(now: at)
        if hidden {
            held = []
            previous = []
            front = ("", "")
            hiddenAt = at
        }
        while let seen = held.first, at - seen.at >= Self.settledAfter {
            held.removeFirst()
            record(seen)
        }
    }

    /// Holds a frame until a later `check` finds it safe to record.
    public mutating func add(_ hashes: [UInt64], at: TimeInterval) {
        guard !isPrivate, !hashes.isEmpty, isClear(at: at) else { return }
        held.append(Seen(at: at, app: front.app, title: front.title, hashes: hashes))
    }

    /// The first frame is the baseline and records nothing.
    private mutating func record(_ seen: Seen) {
        var tiles = Set<Int>()
        if let hashes = seen.hashes {
            defer { previous = hashes }
            guard previous.count == hashes.count else { return }
            tiles = Set(hashes.indices.filter { hashes[$0] != previous[$0] })
            guard !tiles.isEmpty else { return }
            if var last = changes.last, seen.at - last.at <= Self.joinedWithin,
               last.app == seen.app, last.title == seen.title {
                last.at = seen.at
                last.tiles.formUnion(tiles)
                changes[changes.count - 1] = last
                return
            }
        }
        changes.append(Change(at: seen.at, tiles: tiles, app: seen.app, title: seen.title))
        expire(now: seen.at)
        if changes.count > Self.capacity { changes.removeFirst(changes.count - Self.capacity) }
    }

    /// Forgets what is too old. An idle screen brings no new change, so the monitor calls this too.
    public mutating func expire(now: TimeInterval) {
        changes.removeAll { now - $0.at > Self.keptFor }
    }

    /// Changes of the last `seconds`, newest last.
    public func since(_ seconds: TimeInterval, now: TimeInterval) -> [Change] {
        changes.filter { now - $0.at <= min(seconds, Self.keptFor) }
    }
}

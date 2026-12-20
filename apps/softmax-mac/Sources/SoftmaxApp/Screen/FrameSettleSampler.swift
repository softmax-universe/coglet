import Foundation
import CoreGraphics

/// Injectable monotonic millisecond clock for deterministic timing and TTL tests.
public protocol ScreenMonotonicClock: Sendable {
    /// Current monotonic timestamp in milliseconds.
    func nowMs() -> UInt64
    /// Suspends for `milliseconds` (virtual clocks advance immediately).
    func sleep(milliseconds: UInt64) async throws
}

/// Live monotonic clock backed by `DispatchTime.now()` and `Task.sleep`.
public struct SystemScreenMonotonicClock: ScreenMonotonicClock, Sendable {
    public init() {}

    public func nowMs() -> UInt64 {
        DispatchTime.now().uptimeNanoseconds / 1_000_000
    }

    public func sleep(milliseconds: UInt64) async throws {
        guard milliseconds > 0 else { return }
        try await Task.sleep(for: .milliseconds(Int64(min(milliseconds, UInt64(Int64.max)))))
    }
}

/// A captured frame paired with a lightweight visual fingerprint for settle detection.
public struct SettleSample<Frame: Sendable>: Sendable {
    public let frame: Frame
    public let fingerprint: UInt64

    public init(frame: Frame, fingerprint: UInt64) {
        self.frame = frame
        self.fingerprint = fingerprint
    }
}

/// Outcome returned by `FrameSettleSampler.sample`.
public struct SettleSamplerResult<Frame: Sendable>: Sendable {
    public let frame: Frame
    /// `true` when `settleMs == 0` or two consecutive samples matched before timeout.
    public let settled: Bool
    /// Total number of frames sampled during the settle window.
    public let samplesTaken: Int
    /// Monotonic milliseconds elapsed inside the settle window.
    public let elapsedMs: UInt64

    public init(frame: Frame, settled: Bool, samplesTaken: Int, elapsedMs: UInt64) {
        self.frame = frame
        self.settled = settled
        self.samplesTaken = samplesTaken
        self.elapsedMs = elapsedMs
    }
}

/// Bounded `0..250 ms` frame stability sampler that waits for active scrolls or
/// window transitions to settle before committing a captured frame.
/// Expiry of `settleMs` returns the latest captured frame without failing.
public struct FrameSettleSampler: Sendable {
    public static let maxSettleMs: UInt64 = 250
    public static let defaultPollIntervalMs: UInt64 = 40

    public let clock: any ScreenMonotonicClock
    public let pollIntervalMs: UInt64

    public init(
        clock: any ScreenMonotonicClock = SystemScreenMonotonicClock(),
        pollIntervalMs: UInt64 = FrameSettleSampler.defaultPollIntervalMs
    ) {
        self.clock = clock
        self.pollIntervalMs = max(1, min(pollIntervalMs, Self.maxSettleMs))
    }

    /// Samples frames until two consecutive fingerprints match or `min(settleMs, 250)` ms elapse.
    public func sample<Frame: Sendable>(
        settleMs: UInt64,
        capture: @Sendable () async throws -> SettleSample<Frame>
    ) async throws -> SettleSamplerResult<Frame> {
        let boundedSettleMs = min(settleMs, Self.maxSettleMs)
        let startMs = clock.nowMs()

        var latest = try await capture()
        var samplesTaken = 1

        if boundedSettleMs == 0 {
            let elapsed = elapsedSince(startMs)
            return SettleSamplerResult(
                frame: latest.frame,
                settled: true,
                samplesTaken: samplesTaken,
                elapsedMs: elapsed
            )
        }

        while true {
            try Task.checkCancellation()
            let elapsed = elapsedSince(startMs)
            if elapsed >= boundedSettleMs {
                return SettleSamplerResult(
                    frame: latest.frame,
                    settled: false,
                    samplesTaken: samplesTaken,
                    elapsedMs: elapsed
                )
            }

            let remaining = boundedSettleMs - elapsed
            let step = min(pollIntervalMs, remaining)
            try await clock.sleep(milliseconds: step)
            try Task.checkCancellation()

            let next = try await capture()
            samplesTaken += 1

            if next.fingerprint == latest.fingerprint {
                return SettleSamplerResult(
                    frame: next.frame,
                    settled: true,
                    samplesTaken: samplesTaken,
                    elapsedMs: elapsedSince(startMs)
                )
            }
            latest = next
        }
    }

    private func elapsedSince(_ startMs: UInt64) -> UInt64 {
        let now = clock.nowMs()
        return now >= startMs ? now - startMs : 0
    }

    /// Deterministic 64-bit FNV-1a fingerprint over raw bytes.
    public static func dataFingerprint(_ data: Data) -> UInt64 {
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for byte in data {
            hash ^= UInt64(byte)
            hash &*= 0x0000_0100_0000_01b3
        }
        return hash
    }

    /// Fast downsampled 32x32 RGBA visual fingerprint for `CGImage` settle comparisons.
    public static func pixelFingerprint(of image: CGImage) -> UInt64 {
        let side = 32
        let bytesPerRow = side * 4
        var buffer = [UInt8](repeating: 0, count: side * bytesPerRow)
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGImageAlphaInfo.premultipliedLast.rawValue

        let rendered = buffer.withUnsafeMutableBytes { rawBuffer -> Bool in
            guard let baseAddress = rawBuffer.baseAddress,
                  let context = CGContext(
                    data: baseAddress,
                    width: side,
                    height: side,
                    bitsPerComponent: 8,
                    bytesPerRow: bytesPerRow,
                    space: colorSpace,
                    bitmapInfo: bitmapInfo
                  ) else {
                return false
            }
            context.interpolationQuality = .low
            context.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
            return true
        }

        guard rendered else {
            return UInt64(image.width) &<< 32 | UInt64(image.height)
        }
        return dataFingerprint(Data(buffer))
    }
}

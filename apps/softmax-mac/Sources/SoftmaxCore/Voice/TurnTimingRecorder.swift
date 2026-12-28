import Foundation

/// Monotonic per-turn latency milestones for the unified log. Holds
/// only milestone names and millisecond offsets: no transcript, audio or token.
public struct TurnTimingRecorder: Sendable {
    public enum Milestone: String, CaseIterable, Sendable {
        case keyDown = "key_down", captureStart = "capture_start", firstUpload = "first_upload", keyUp = "key_up"
        /// The words are known, then handed to the paired router; its reply's first words and first sound follow.
        case transcript, sent
        /// The first validated app was handed to macOS; not its launch finishing or its window showing.
        case nativeLaunchDispatch = "native_launch_dispatch"
        case firstWords = "first_words"
        case firstAudio = "first_audio", playbackEnd = "playback_end", bargeIn = "barge_in"
    }
    private let clock: @Sendable () -> UInt64  // nanoseconds, monotonic
    private var origin: UInt64?
    public private(set) var marks: [Milestone: Int] = [:]

    public init(clock: @escaping @Sendable () -> UInt64 = { DispatchTime.now().uptimeNanoseconds }) { self.clock = clock }

    /// key_down starts a new turn; other milestones record once per turn and
    /// are ignored before key_down or if time ran backwards.
    public mutating func mark(_ milestone: Milestone) {
        let t = clock()
        if milestone == .keyDown { origin = t; marks = [.keyDown: 0]; return }
        guard let origin, marks[milestone] == nil, t >= origin else { return }
        marks[milestone] = Int((t - origin) / 1_000_000)
    }
    /// Redacted single-line diagnostics, milestones in canonical order.
    public var diagnostics: String {
        Milestone.allCases.compactMap { m in marks[m].map { "\(m.rawValue)=\($0)ms" } }.joined(separator: " ")
    }
}

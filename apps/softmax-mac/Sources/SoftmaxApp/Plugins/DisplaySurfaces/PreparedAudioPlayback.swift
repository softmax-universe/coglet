import AVFoundation
import Foundation

/// A one-way ownership handoff, not a Sendable AVAudioPlayer. Preparation has sole access
/// until init returns; afterward the only access is a locked, destructive take on MainActor.
/// A discarded handoff stops and releases its player (including a cancelled, late result).
final class PreparedAudioPlayback: @unchecked Sendable {
    enum Failure: Error { case invalidDuration, preparationFailed }
    private let lock = NSLock()
    private var player: AVAudioPlayer?

    nonisolated init(data: Data) throws {
        try Task.checkCancellation()
        let player = try AVAudioPlayer(data: data)
        guard player.duration.isFinite, player.duration > 0,
              player.duration <= AudioSurfaceSession.maxSeconds else {
            throw Failure.invalidDuration
        }
        player.enableRate = true
        guard player.prepareToPlay() else {
            player.stop()
            throw Failure.preparationFailed
        }
        // prepareToPlay cannot be interrupted. Never hand a cancelled player to the UI.
        if Task.isCancelled {
            player.stop()
            throw CancellationError()
        }
        self.player = player
    }

    @MainActor func takePlayer() -> AVAudioPlayer? {
        lock.lock()
        defer { lock.unlock() }
        let result = player
        player = nil
        return result
    }

    deinit { player?.stop() }
}

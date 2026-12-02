import Foundation

// MARK: - Normalized Speech Pacing Events (`spec/capabilities/speech.md`)

public enum OverlaySpeechPlaybackState: String, Equatable, Sendable, Codable {
    case playing
    case ducked
    case stopped
    case finished
}

/// Normalized `speech.position` payload (`{stream, chunk, item, played_ms, position_ms, state}`).
public struct OverlaySpeechPositionEvent: Equatable, Sendable {
    public let stream: String
    public let chunk: UInt64
    public let item: String
    public let playedMS: UInt64
    public let positionMS: UInt64
    public let state: OverlaySpeechPlaybackState

    public init(
        stream: String,
        chunk: UInt64,
        item: String,
        playedMS: UInt64,
        positionMS: UInt64,
        state: OverlaySpeechPlaybackState
    ) {
        self.stream = stream
        self.chunk = chunk
        self.item = item
        self.playedMS = playedMS
        self.positionMS = positionMS
        self.state = state
    }
}

public enum OverlaySpeechBargeInReflex: String, Equatable, Sendable, Codable {
    case stopped
    case ducked
}

/// Normalized `speech.barge_in` payload (`{utterance, stream, item, played_ms, position_ms, reflex}`).
public struct OverlaySpeechBargeInEvent: Equatable, Sendable {
    public let utterance: String
    public let stream: String
    public let item: String
    public let playedMS: UInt64
    public let positionMS: UInt64
    public let reflex: OverlaySpeechBargeInReflex

    public init(
        utterance: String,
        stream: String,
        item: String,
        playedMS: UInt64,
        positionMS: UInt64,
        reflex: OverlaySpeechBargeInReflex
    ) {
        self.utterance = utterance
        self.stream = stream
        self.item = item
        self.playedMS = playedMS
        self.positionMS = positionMS
        self.reflex = reflex
    }
}

// MARK: - Staged Overlay Beat

public struct OverlayPacedBeat: Equatable, Sendable {
    public let overlayID: String
    public let paceStream: String
    public let sayIndex: UInt64
    public var released: Bool

    public init(overlayID: String, paceStream: String, sayIndex: UInt64 = 0, released: Bool = false) {
        self.overlayID = overlayID
        self.paceStream = paceStream
        self.sayIndex = sayIndex
        self.released = released
    }
}

// MARK: - Overlay Speech Pacer

/// Subscribes to native `speech.position` and `speech.barge_in` events to pace overlay
/// reveals against speech beats and pause cleanly on interruption (`overlay.pause` /
/// `overlay.resume` / `overlay.clear`) WITHOUT wiping already-drawn live marks.
@MainActor
public final class OverlaySpeechPacer {
    private var beatsByOverlayID: [String: OverlayPacedBeat] = [:]
    private var beatOrder: [String] = []
    private var latestPositionByStream: [String: OverlaySpeechPositionEvent] = [:]
    private var pausedItemIDs: Set<String> = []
    private(set) public var isPaused: Bool = false

    /// Invoked when a staged beat is released in lockstep with `speech.position`.
    public var onReleaseBeat: (@MainActor (String) -> Void)?
    /// Invoked when pause state transitions (`(isPaused, targetOverlayID?)`).
    public var onPauseChanged: (@MainActor (Bool, String?) -> Void)?

    public init(
        onReleaseBeat: (@MainActor (String) -> Void)? = nil,
        onPauseChanged: (@MainActor (Bool, String?) -> Void)? = nil
    ) {
        self.onReleaseBeat = onReleaseBeat
        self.onPauseChanged = onPauseChanged
    }

    public var pendingBeats: [OverlayPacedBeat] {
        beatOrder.compactMap { beatsByOverlayID[$0] }.filter { !$0.released }
    }

    public var releasedOverlayIDs: [String] {
        beatOrder.compactMap { id in
            guard let beat = beatsByOverlayID[id], beat.released else { return nil }
            return id
        }
    }

    public func isItemPaused(_ overlayID: String) -> Bool {
        isPaused || pausedItemIDs.contains(overlayID)
    }

    /// Registers a speech-paced overlay item. If `speech.position` has already reached
    /// `sayIndex` on `paceStream` and pacing is not paused, releases immediately.
    @discardableResult
    public func register(overlayID: String, paceStream: String, sayIndex: UInt64?) -> Bool {
        let targetIndex = sayIndex ?? 0
        if beatsByOverlayID[overlayID] == nil {
            beatOrder.append(overlayID)
        }
        beatsByOverlayID[overlayID] = OverlayPacedBeat(
            overlayID: overlayID,
            paceStream: paceStream,
            sayIndex: targetIndex,
            released: false
        )

        if !isItemPaused(overlayID), let latest = latestPositionByStream[paceStream],
           shouldRelease(beatIndex: targetIndex, given: latest) {
            releaseBeat(overlayID)
            return true
        }
        return false
    }

    /// Consumes a `speech.position` progress event and releases eligible beats in order.
    public func receiveSpeechPosition(_ event: OverlaySpeechPositionEvent) {
        if let previous = latestPositionByStream[event.stream], event.positionMS < previous.positionMS {
            // Non-monotonic regression is ignored safely per speech spec.
            return
        }
        latestPositionByStream[event.stream] = event

        guard !isPaused else { return }
        flushEligibleBeats(forStream: event.stream, position: event)
    }

    /// Consumes a `speech.barge_in` event: immediately pauses all overlay pacing at the
    /// current boundary WITHOUT wiping already-drawn marks.
    public func receiveSpeechBargeIn(_ event: OverlaySpeechBargeInEvent) {
        _ = event
        pause(id: nil)
    }

    /// Pauses pacing globally (`id == nil`) or for a specific overlay item without clearing marks.
    public func pause(id: String? = nil) {
        if let id {
            if pausedItemIDs.insert(id).inserted {
                onPauseChanged?(true, id)
            }
        } else {
            let changed = !isPaused
            isPaused = true
            if changed {
                onPauseChanged?(true, nil)
            }
        }
    }

    /// Resumes paused pacing (`id == nil` resumes global pause and all per-item pauses)
    /// and flushes any staged beats already reached by known `speech.position`.
    public func resume(id: String? = nil) {
        if let id {
            let removed = pausedItemIDs.remove(id) != nil
            if removed {
                onPauseChanged?(false, id)
            }
            if !isPaused, let beat = beatsByOverlayID[id], !beat.released,
               let latest = latestPositionByStream[beat.paceStream],
               shouldRelease(beatIndex: beat.sayIndex, given: latest) {
                releaseBeat(id)
            }
        } else {
            let wasPaused = isPaused || !pausedItemIDs.isEmpty
            isPaused = false
            pausedItemIDs.removeAll()
            if wasPaused {
                onPauseChanged?(false, nil)
            }
            for (stream, position) in latestPositionByStream {
                flushEligibleBeats(forStream: stream, position: position)
            }
        }
    }

    /// Clears staged pacing state for one overlay ID or all overlays (`id == nil`).
    public func clear(id: String? = nil) {
        if let id {
            beatsByOverlayID.removeValue(forKey: id)
            beatOrder.removeAll { $0 == id }
            pausedItemIDs.remove(id)
        } else {
            beatsByOverlayID.removeAll()
            beatOrder.removeAll()
            pausedItemIDs.removeAll()
            isPaused = false
        }
    }

    private func flushEligibleBeats(forStream stream: String, position: OverlaySpeechPositionEvent) {
        for overlayID in beatOrder {
            guard let beat = beatsByOverlayID[overlayID],
                  !beat.released,
                  beat.paceStream == stream,
                  !isItemPaused(overlayID),
                  shouldRelease(beatIndex: beat.sayIndex, given: position) else {
                continue
            }
            releaseBeat(overlayID)
        }
    }

    private func shouldRelease(beatIndex: UInt64, given position: OverlaySpeechPositionEvent) -> Bool {
        switch position.state {
        case .playing, .ducked:
            return position.chunk >= beatIndex
        case .finished:
            return true
        case .stopped:
            return false
        }
    }

    private func releaseBeat(_ overlayID: String) {
        guard var beat = beatsByOverlayID[overlayID], !beat.released else { return }
        beat.released = true
        beatsByOverlayID[overlayID] = beat
        onReleaseBeat?(overlayID)
    }
}

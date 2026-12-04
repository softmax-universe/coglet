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
    /// Non-nil for a per-part beat (`registerParts`); nil for a whole-overlay beat.
    public let partID: String?

    public init(overlayID: String, paceStream: String, sayIndex: UInt64 = 0, released: Bool = false, partID: String? = nil) {
        self.overlayID = overlayID
        self.paceStream = paceStream
        self.sayIndex = sayIndex
        self.released = released
        self.partID = partID
    }
}

// MARK: - Overlay Speech Pacer

/// Subscribes to native `speech.position` and `speech.barge_in` events to pace overlay
/// reveals against speech beats and pause cleanly on interruption (`overlay.pause` /
/// `overlay.resume` / `overlay.clear`) WITHOUT wiping already-drawn live marks.
@MainActor
public final class OverlaySpeechPacer {
    /// Keyed by overlay id for whole-overlay beats and `overlayID + "\u{1F}" + partID` for part beats.
    private var beatsByOverlayID: [String: OverlayPacedBeat] = [:]
    private var beatOrder: [String] = []
    private var latestPositionByStream: [String: OverlaySpeechPositionEvent] = [:]
    private var pausedItemIDs: Set<String> = []
    private(set) public var isPaused: Bool = false

    /// Invoked when a staged beat is released in lockstep with `speech.position`.
    public var onReleaseBeat: (@MainActor (String) -> Void)?
    /// Invoked (instead of `onReleaseBeat`) when one part beat of `registerParts` is released
    /// (`(overlayID, partID)`). Parts of one overlay always release in registration order.
    public var onReleasePart: (@MainActor (String, String) -> Void)?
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
            guard let beat = beatsByOverlayID[id], beat.released, beat.partID == nil else { return nil }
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
        removePartBeats(of: overlayID)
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

    /// Registers a speech-paced multi-part overlay (a sketch): part `k` (0-based, in `partIDs`
    /// order) releases once playback reaches chunk `sayIndex + k`, so every part gets its own
    /// speech beat instead of the whole drawing appearing at one index. `finished` releases all.
    /// Replaces any earlier beats of `overlayID`. Returns the part ids released immediately
    /// (already-reached position, not paused), in order.
    @discardableResult
    public func registerParts(overlayID: String, paceStream: String, sayIndex: UInt64?, partIDs: [String]) -> [String] {
        clear(id: overlayID, keepPause: true)
        let base = sayIndex ?? 0
        for (offset, partID) in partIDs.enumerated() {
            let key = Self.partKey(overlayID, partID)
            beatOrder.append(key)
            beatsByOverlayID[key] = OverlayPacedBeat(overlayID: overlayID, paceStream: paceStream,
                                                     sayIndex: base + UInt64(offset), released: false, partID: partID)
        }
        var releasedNow: [String] = []
        if !isItemPaused(overlayID), let latest = latestPositionByStream[paceStream] {
            for partID in partIDs {
                let key = Self.partKey(overlayID, partID)
                guard let beat = beatsByOverlayID[key], !beat.released, shouldRelease(beatIndex: beat.sayIndex, given: latest) else { continue }
                releaseBeat(key)
                releasedNow.append(partID)
            }
        }
        return releasedNow
    }

    /// Part ids of `overlayID` still waiting for their speech beat, in registration order.
    public func pendingPartIDs(for overlayID: String) -> [String] {
        beatOrder.compactMap { key in
            guard let beat = beatsByOverlayID[key], beat.overlayID == overlayID, !beat.released else { return nil }
            return beat.partID
        }
    }

    /// Forgets part beats (e.g. the part was erased) without touching the other parts.
    public func dropParts(overlayID: String, partIDs: [String]) {
        for partID in partIDs {
            let key = Self.partKey(overlayID, partID)
            beatsByOverlayID.removeValue(forKey: key)
            beatOrder.removeAll { $0 == key }
        }
    }

    /// Registers beats for parts added after `registerParts` (e.g. `overlay.edit add`), continuing
    /// after the last registered part of `overlayID`. No-op for an overlay without a part pace.
    @discardableResult
    public func appendParts(overlayID: String, partIDs: [String]) -> [String] {
        let existing = beatOrder.compactMap { beatsByOverlayID[$0] }.filter { $0.overlayID == overlayID && $0.partID != nil }
        guard let last = existing.last else { return [] }
        var next = last.sayIndex + 1
        var releasedNow: [String] = []
        for partID in partIDs {
            let key = Self.partKey(overlayID, partID)
            if beatsByOverlayID[key] == nil { beatOrder.append(key) }
            beatsByOverlayID[key] = OverlayPacedBeat(overlayID: overlayID, paceStream: last.paceStream,
                                                     sayIndex: next, released: false, partID: partID)
            next += 1
            if !isItemPaused(overlayID), let latest = latestPositionByStream[last.paceStream],
               shouldRelease(beatIndex: next - 1, given: latest) {
                releaseBeat(key)
                releasedNow.append(partID)
            }
        }
        return releasedNow
    }

    private static func partKey(_ overlayID: String, _ partID: String) -> String { overlayID + "\u{1F}" + partID }

    private func removePartBeats(of overlayID: String) {
        let keys = beatOrder.filter { beatsByOverlayID[$0]?.overlayID == overlayID && beatsByOverlayID[$0]?.partID != nil }
        for key in keys { beatsByOverlayID.removeValue(forKey: key) }
        beatOrder.removeAll { keys.contains($0) }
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
            if !isPaused {
                for key in beatOrder {
                    guard let beat = beatsByOverlayID[key], beat.overlayID == id, !beat.released,
                          let latest = latestPositionByStream[beat.paceStream],
                          shouldRelease(beatIndex: beat.sayIndex, given: latest) else { continue }
                    releaseBeat(key)
                }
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
        clear(id: id, keepPause: false)
    }

    private func clear(id: String?, keepPause: Bool) {
        if let id {
            let keys = beatOrder.filter { $0 == id || beatsByOverlayID[$0]?.overlayID == id }
            for key in keys { beatsByOverlayID.removeValue(forKey: key) }
            beatsByOverlayID.removeValue(forKey: id)
            beatOrder.removeAll { $0 == id || keys.contains($0) }
            if !keepPause { pausedItemIDs.remove(id) }
        } else {
            beatsByOverlayID.removeAll()
            beatOrder.removeAll()
            pausedItemIDs.removeAll()
            isPaused = false
        }
    }

    private func flushEligibleBeats(forStream stream: String, position: OverlaySpeechPositionEvent) {
        for key in beatOrder {
            guard let beat = beatsByOverlayID[key],
                  !beat.released,
                  beat.paceStream == stream,
                  !isItemPaused(beat.overlayID),
                  shouldRelease(beatIndex: beat.sayIndex, given: position) else {
                continue
            }
            releaseBeat(key)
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

    private func releaseBeat(_ key: String) {
        guard var beat = beatsByOverlayID[key], !beat.released else { return }
        beat.released = true
        beatsByOverlayID[key] = beat
        if let partID = beat.partID {
            onReleasePart?(beat.overlayID, partID)
        } else {
            onReleaseBeat?(beat.overlayID)
        }
    }
}

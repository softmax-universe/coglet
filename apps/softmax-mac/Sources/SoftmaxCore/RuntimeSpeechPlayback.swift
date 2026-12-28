import Foundation
import FaceMac

/// Product ADAPTER renderer. One synthesis at a time, bounded PCM, and native
/// queue backpressure. A successful callback means Face's played-back callback.
@MainActor public final class RuntimeSpeechPlayback {
    private struct Item {
        let key = UUID()
        let text: String
        let stream: String
        let chunk: UInt64
        var final: Bool
        /// Streamed PCM chunk: frames accumulate until `audioComplete`; no synthesis.
        var audio = false
        var pcm: [PCMFrame] = []
        var audioComplete = false
        let deadline: UInt64
        let complete: (String?) -> Void
    }
    private struct Stream { var next: UInt64 = 0; var closed = false }
    private let session: FacePlaybackSession
    private let synthesis: any LocalSpeechSynthesis
    private let now: () -> UInt64
    /// Only live streams count toward admission. Closed input is still live until
    /// its final queued/native item terminates.
    private var streams: [String: Stream] = [:]
    /// speech.md requires tombstones for the adapter action-retention window.
    /// Match SurfaceActionLedger's 24 hours plus its maximum admitted deadline
    /// lead (60 seconds), conservatively measured from playback retirement.
    /// This is time-bounded, NOT count-bounded: volume must not weaken replay checks.
    private static let retiredRetention: UInt64 = (24 * 60 * 60 + 60) * 1_000_000
    private var retired: [String: UInt64] = [:]
    private var lastRetiredPrune: UInt64?

    private func retire(_ stream: String) {
        guard streams.removeValue(forKey: stream) != nil else { return }
        retired[stream] = now()
    }
    private func pruneRetired() {
        let time = now()
        // Avoid scanning a day's history on every chunk. Late pruning is safe.
        if let lastRetiredPrune, time >= lastRetiredPrune,
           time - lastRetiredPrune < 60_000_000 { return }
        lastRetiredPrune = time
        for (stream, since) in retired {
            if since > time { retired[stream] = time } // a restarted test/host clock
            else if time - since >= Self.retiredRetention { retired[stream] = nil }
        }
    }
    private var activeStream: String?
    private var queue: [Item] = []
    private var current: Item?
    private var token: UUID?
    private var frames: [PCMFrame] = []
    private var offset = 0
    private var cancelSynthesis: (@MainActor () -> Void)?
    private var feeding: Task<Void, Never>?
    private var expiry: Task<Void, Never>?
    private var idleSince: TimeInterval?
    /// A stream's first audio reached the player.
    public var onStreamStarted: ((String) -> Void)?
    /// A final item finished playing (or `closeStream` found the stream already drained).
    public var onStreamDrained: ((String) -> Void)?
    public init(session: FacePlaybackSession, synthesis: any LocalSpeechSynthesis,
                now: @escaping () -> UInt64 = { DispatchTime.now().uptimeNanoseconds / 1000 }) {
        self.session = session; self.synthesis = synthesis; self.now = now
        session.onResult = { [weak self] cancelled in
            guard let self, let item = current else { return }
            current = nil; token = nil; frames = []; offset = 0
            feeding?.cancel(); feeding = nil; cancelSynthesis = nil
            expiry?.cancel(); expiry = nil
            if cancelled {
                item.complete("cancelled"); stop()
            } else {
                if item.final { retire(item.stream); activeStream = nil; idleSince = nil }
                else { idleSince = ProcessInfo.processInfo.systemUptime }
                item.complete(nil)
                if item.final { onStreamDrained?(item.stream) }
                startNext()
            }
        }
    }
    public func enqueue(text: String, stream: String, chunk: UInt64, final: Bool, deadline: UInt64 = .max,
                        completion: @escaping (String?) -> Void) {
        guard now() < deadline else { completion("deadline_exceeded"); return }
        if let idleSince, ProcessInfo.processInfo.systemUptime - idleSince >= 60 { stop() }
        guard !text.isEmpty, text.utf8.count <= 4096 else { completion("invalid_argument"); return }
        guard queue.count + (current == nil ? 0 : 1) < 64 else { completion("resource_exhausted"); return }
        pruneRetired()
        guard retired[stream] == nil else { completion("conflict"); return }
        guard streams[stream] != nil || streams.count < 4096 else { completion("resource_exhausted"); return }
        var state = streams[stream] ?? Stream()
        guard !state.closed, state.next == chunk, chunk < 64,
              activeStream == nil || activeStream == stream else { completion("conflict"); return }
        state.next += 1; state.closed = final; streams[stream] = state
        activeStream = stream; idleSince = nil
        queue.append(Item(text: text, stream: stream, chunk: chunk, final: final, deadline: deadline, complete: completion))
        startNext()
    }
    /// Streamed neural-TTS audio. `seq == 0` opens chunk `chunk`; later `seq`s append frames to
    /// the same playback token. `final` (stream end) requires `finalAudio`.
    public func enqueueAudio(stream: String, chunk: UInt64, seq: UInt64, frames newFrames: [PCMFrame],
                             finalAudio: Bool, final: Bool, deadline: UInt64 = .max,
                             completion: @escaping (String?) -> Void) {
        guard (!final || finalAudio), seq == 0 ? !newFrames.isEmpty : (!newFrames.isEmpty || finalAudio) else {
            completion("invalid_argument"); return
        }
        guard now() < deadline else { completion("deadline_exceeded"); return }
        if seq == 0 {
            if let idleSince, ProcessInfo.processInfo.systemUptime - idleSince >= 60 { stop() }
            guard queue.count + (current == nil ? 0 : 1) < 64 else { completion("resource_exhausted"); return }
            pruneRetired()
            guard retired[stream] == nil else { completion("conflict"); return }
            guard streams[stream] != nil || streams.count < 4096 else { completion("resource_exhausted"); return }
            var state = streams[stream] ?? Stream()
            guard !state.closed, state.next == chunk, chunk < 64,
                  activeStream == nil || activeStream == stream else { completion("conflict"); return }
            state.next += 1; state.closed = final; streams[stream] = state
            activeStream = stream; idleSince = nil
            var item = Item(text: "", stream: stream, chunk: chunk, final: final, deadline: deadline, complete: completion)
            item.audio = true; item.pcm = newFrames; item.audioComplete = finalAudio
            queue.append(item)
            startNext()
            return
        }
        guard streams[stream]?.closed != true || (current?.stream == stream && current?.chunk == chunk && current?.audioComplete == false)
                || queue.contains(where: { $0.stream == stream && $0.chunk == chunk && $0.audio && !$0.audioComplete }) else {
            completion("conflict"); return
        }
        if var cur = current, cur.audio, cur.stream == stream, cur.chunk == chunk, !cur.audioComplete {
            guard frames.count + newFrames.count <= 8192 else { completion("resource_exhausted"); return }
            frames.append(contentsOf: newFrames)
            cur.audioComplete = finalAudio
            if final { cur.final = true; streams[stream]?.closed = true }
            current = cur
            completion(nil)
            feed(); ensureFeeding(for: cur)
        } else if let idx = queue.firstIndex(where: { $0.stream == stream && $0.chunk == chunk && $0.audio && !$0.audioComplete }) {
            guard queue[idx].pcm.count + newFrames.count <= 8192 else { completion("resource_exhausted"); return }
            queue[idx].pcm.append(contentsOf: newFrames)
            queue[idx].audioComplete = finalAudio
            if final { queue[idx].final = true; streams[stream]?.closed = true }
            completion(nil)
        } else { completion("conflict") }
    }
    /// The stream will receive no more chunks. If everything already played, report it drained
    /// immediately so the next (proactive) turn is not locked out.
    public func closeStream(_ stream: String) {
        streams[stream]?.closed = true
        if let idx = queue.lastIndex(where: { $0.stream == stream }) {
            queue[idx].final = true
            if queue[idx].audio { queue[idx].audioComplete = true }
        } else if current?.stream == stream {
            current?.final = true
            if current?.audio == true, current?.audioComplete == false { current?.audioComplete = true; feed() }
        } else if activeStream == stream {
            retire(stream)
            activeStream = nil; idleSince = nil
            onStreamDrained?(stream)
        }
    }
    public func stop() {
        let old = current; let waiting = queue
        current = nil; queue = []; token = nil; frames = []; offset = 0
        feeding?.cancel(); feeding = nil
        expiry?.cancel(); expiry = nil
        let cancel = cancelSynthesis; cancelSynthesis = nil
        // Retire before invoking any cancellation callbacks; stop never clears
        // replay history, including a drained stream waiting for another chunk.
        for stream in Array(streams.keys) { retire(stream) }
        activeStream = nil; idleSince = nil
        cancel?(); session.stop()
        old?.complete("cancelled")
        for item in waiting { item.complete("cancelled") }
    }
    private func startNext() {
        guard current == nil, !queue.isEmpty else { return }
        let item = queue.removeFirst(); current = item
        guard now() < item.deadline else { fail("deadline_exceeded"); return }
        token = session.begin()
        if item.deadline != .max {
            expiry = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .milliseconds(10))
                    guard !Task.isCancelled, let self, self.current?.key == item.key else { return }
                    if self.now() >= item.deadline { self.fail("deadline_exceeded"); return }
                }
            }
        }
        if item.audio {
            frames = item.pcm; offset = 0
            feed()
            ensureFeeding(for: item)
            return
        }
        let cancel = synthesis.synthesize(item.text) { [weak self] result in
            guard let self, current?.key == item.key else { return }
            switch result {
            case .failure: fail("unavailable")
            case .success(let pcm):
                guard !pcm.isEmpty, pcm.count <= 8192,
                      pcm.reduce(0, { $0 + $1.samples.count }) <= 1_920_000 else { fail("resource_exhausted"); return }
                frames = pcm; offset = 0
                feed()
                ensureFeeding(for: item)
            }
        }
        // A synchronous failure/completion cannot leave a stale cancellation.
        if current?.key == item.key { cancelSynthesis = cancel }
    }
    /// Keep retrying unscheduled PCM after native drain (capacity bursts > 10 s).
    private func ensureFeeding(for item: Item) {
        guard feeding == nil, current?.key == item.key else { return }
        guard offset < frames.count || (current?.audio == true && current?.audioComplete == false) else { return }
        feeding = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(20))
                guard !Task.isCancelled, let self, self.current?.key == item.key else { return }
                self.session.speech.tick(); self.feed()
                if self.offset >= self.frames.count, self.current?.audio != true || self.current?.audioComplete == true {
                    self.feeding = nil; return
                }
            }
        }
    }
    private func feed() {
        guard let current, let token else { return }
        guard now() < current.deadline else { fail("deadline_exceeded"); return }
        while offset < frames.count {
            do {
                try session.speech.enqueue(frames[offset], token: token); offset += 1
                if current.chunk == 0, offset == 1 { onStreamStarted?(current.stream) }
            }
            catch FacePlaybackError.capacity { return } // retry unchanged PCM after native drain
            catch { fail("unavailable"); return }
        }
        // A streamed chunk finishes its sink token only once all of its audio arrived.
        if current.audio && !current.audioComplete { return }
        do { try session.speech.finish(token: token) }
        catch { fail("unavailable") }
    }
    private func fail(_ code: String) {
        guard let item = current else { return }
        current = nil
        item.complete(code)
        stop() // a failed chunk closes its stream and cancels successors
    }
}

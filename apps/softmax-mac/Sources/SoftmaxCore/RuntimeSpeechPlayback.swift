import Foundation
import FaceMac

/// Product ADAPTER renderer. One synthesis at a time, bounded PCM, and native
/// queue backpressure. A successful callback means Face's played-back callback.
@MainActor public final class RuntimeSpeechPlayback {
    private struct Item {
        let key = UUID()
        let text: String
        let stream: String
        var final: Bool
        var audio: [PCMFrame]? = nil
        var audioComplete = true
        var nextSeq: UInt64 = 0
        var chunk: UInt64 = 0
        var sampleCount = 0
        let deadline: UInt64
        let complete: (String?) -> Void
    }
    private struct Stream { var next: UInt64 = 0; var closed = false }
    private let session: FacePlaybackSession
    private let synthesis: any LocalSpeechSynthesis
    private let now: () -> UInt64
    private var streams: [String: Stream] = [:]
    private var activeStream: String?
    private var queue: [Item] = []
    private var current: Item?
    private var token: UUID?
    private var frames: [PCMFrame] = []
    private var offset = 0
    private var cancelSynthesis: (@MainActor () -> Void)?
    private var feeding: Task<Void, Never>?
    private var expiry: Task<Void, Never>?
    private var finishedAudio = false
    private var idleSince: TimeInterval?
    public var willBegin: (() -> Void)?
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
                if item.final { activeStream = nil }
                else { idleSince = ProcessInfo.processInfo.systemUptime }
                item.complete(nil); startNext()
            }
        }
    }
    public func enqueue(text: String, stream: String, chunk: UInt64, final: Bool, deadline: UInt64 = .max,
                        completion: @escaping (String?) -> Void) {
        guard now() < deadline else { completion("deadline_exceeded"); return }
        if let idleSince, ProcessInfo.processInfo.systemUptime - idleSince >= 60 { stop() }
        guard !text.isEmpty, text.utf8.count <= 4096 else { completion("invalid_argument"); return }
        guard queue.count + (current == nil ? 0 : 1) < 64 else { completion("resource_exhausted"); return }
        guard streams[stream] != nil || streams.count < 4096 else { completion("resource_exhausted"); return }
        var state = streams[stream] ?? Stream()
        guard !state.closed, state.next == chunk, chunk < 64,
              (activeStream == nil || activeStream == stream), !hasOpenAudio(stream) else { completion("conflict"); return }
        state.next += 1; state.closed = final; streams[stream] = state
        activeStream = stream; idleSince = nil
        queue.append(Item(text: text, stream: stream, final: final, deadline: deadline, complete: completion))
        startNext()
    }
    /// PCM chunks and synthesized fallback text share this one ordered queue.
    public func enqueueAudio(frames pcm: [PCMFrame], stream: String, chunk: UInt64,
                             seq: UInt64, finalAudio: Bool, final: Bool,
                             completion: @escaping (String?) -> Void) {
        guard (!final || finalAudio), seq < 4096,
              seq == 0 ? !pcm.isEmpty : (!pcm.isEmpty || finalAudio),
              pcm.allSatisfy({ $0.sampleRate == 24_000 && !$0.samples.isEmpty && $0.samples.allSatisfy(\.isFinite) }) else {
            completion("invalid_argument"); return
        }
        let samples = pcm.reduce(0) { $0 + $1.samples.count }
        if seq == 0 {
            guard queue.count + (current == nil ? 0 : 1) < 64,
                  streams[stream] != nil || streams.count < 4096 else { completion("resource_exhausted"); return }
            var state = streams[stream] ?? Stream()
            guard !state.closed, state.next == chunk, chunk < 64,
                  activeStream == nil || activeStream == stream,
                  !hasOpenAudio(stream) else { completion("conflict"); return }
            guard samples <= 1_000_000 else { completion("resource_exhausted"); return }
            state.next += 1; state.closed = final; streams[stream] = state
            activeStream = stream; idleSince = nil
            queue.append(Item(text: "", stream: stream, final: final, audio: pcm,
                              audioComplete: finalAudio, nextSeq: 1, chunk: chunk,
                              sampleCount: samples, deadline: .max, complete: completion))
            startNext()
        } else {
            if var item = current, item.stream == stream, item.chunk == chunk, item.audio != nil {
                guard !item.audioComplete, item.nextSeq == seq else { completion("conflict"); return }
                guard item.sampleCount + samples <= 1_000_000 else { completion("resource_exhausted"); return }
                item.audioComplete = finalAudio; item.nextSeq += 1; item.sampleCount += samples
                item.audio?.append(contentsOf: pcm)
                if final { item.final = true; streams[stream]?.closed = true }
                current = item; frames.append(contentsOf: pcm)
                ensureFeeding(for: item.key)
            } else if let index = queue.firstIndex(where: { $0.stream == stream && $0.chunk == chunk && $0.audio != nil }) {
                guard !queue[index].audioComplete, queue[index].nextSeq == seq else { completion("conflict"); return }
                guard queue[index].sampleCount + samples <= 1_000_000 else { completion("resource_exhausted"); return }
                queue[index].audioComplete = finalAudio; queue[index].nextSeq += 1
                queue[index].sampleCount += samples; queue[index].audio?.append(contentsOf: pcm)
                if final { queue[index].final = true; streams[stream]?.closed = true }
            } else { completion("conflict") }
        }
    }
    private func hasOpenAudio(_ stream: String) -> Bool {
        (current.map { $0.stream == stream && !$0.audioComplete } ?? false)
            || queue.contains { $0.stream == stream && !$0.audioComplete }
    }
    /// End-of-turn closes admission without interrupting already queued playback.
    public func closeStream(_ stream: String) {
        guard !hasOpenAudio(stream) else { fail("conflict"); return }
        streams[stream]?.closed = true
        if let index = queue.lastIndex(where: { $0.stream == stream }) { queue[index].final = true }
        else if current?.stream == stream { current?.final = true }
        if current == nil && queue.isEmpty && activeStream == stream { activeStream = nil }
    }
    private func ensureFeeding(for key: UUID) {
        feed()
        guard current?.key == key, offset < frames.count, feeding == nil else { return }
        feeding = Task { [weak self] in
            defer { if self?.current?.key == key { self?.feeding = nil } }
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(20)) } catch { return }
                guard let self, self.current?.key == key else { return }
                self.session.speech.tick(); self.feed()
                if self.offset >= self.frames.count { return }
            }
        }
    }
    public func stop() {
        let old = current; let waiting = queue
        current = nil; queue = []; token = nil; frames = []; offset = 0
        feeding?.cancel(); feeding = nil
        expiry?.cancel(); expiry = nil
        let cancel = cancelSynthesis; cancelSynthesis = nil
        if let activeStream { streams[activeStream]?.closed = true }
        activeStream = nil; idleSince = nil
        cancel?(); session.stop()
        old?.complete("cancelled")
        for item in waiting { item.complete("cancelled") }
    }
    private func startNext() {
        guard current == nil, !queue.isEmpty else { return }
        let item = queue.removeFirst(); current = item
        guard now() < item.deadline else { fail("deadline_exceeded"); return }
        willBegin?()
        token = session.begin(); finishedAudio = false
        if item.deadline != .max {
            expiry = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .milliseconds(10))
                    guard !Task.isCancelled, let self, self.current?.key == item.key else { return }
                    if self.now() >= item.deadline { self.fail("deadline_exceeded"); return }
                }
            }
        }
        if let audio = item.audio {
            frames = audio; offset = 0; ensureFeeding(for: item.key); return
        }
        let cancel = synthesis.synthesize(item.text) { [weak self] result in
            guard let self, current?.key == item.key else { return }
            switch result {
            case .failure: fail("unavailable")
            case .success(let pcm):
                guard !pcm.isEmpty, pcm.count <= 8192,
                      pcm.reduce(0, { $0 + $1.samples.count }) <= 1_920_000 else { fail("resource_exhausted"); return }
                frames = pcm; offset = 0
                ensureFeeding(for: item.key)
            }
        }
        // A synchronous failure/completion cannot leave a stale cancellation.
        if current?.key == item.key { cancelSynthesis = cancel }
    }
    private func feed() {
        guard let current, let token else { return }
        guard now() < current.deadline else { fail("deadline_exceeded"); return }
        while offset < frames.count {
            do { try session.speech.enqueue(frames[offset], token: token); offset += 1 }
            catch FacePlaybackError.capacity { return } // retry unchanged PCM after native drain
            catch { fail("unavailable"); return }
        }
        guard current.audioComplete, !finishedAudio else { return }
        finishedAudio = true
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
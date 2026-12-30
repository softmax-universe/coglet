import Foundation
import FaceMac

/// Native, opt-in capture owner. Energy segmentation is local; providers retain
/// their existing manual-turn protocol and SDK admission gate. No audio is saved.
@MainActor public final class HandsFreeCapture {
    /// A cancelled consumer ends an adapter's `frames` for good, so each start makes a new one.
    private let makeAudio: @MainActor () -> any AudioCapture
    private var audio: (any AudioCapture)?
    public private(set) var isOpen = false
    public private(set) var operation: UInt64 = 0
    public var onBegin: ((UInt64) -> Void)?
    public var onFrame: ((PCMFrame, UInt64) -> Void)?
    public var onSubmit: ((Utterance) -> Void)?
    public var onFailure: (() -> Void)?
    public var onChange: (() -> Void)?
    private var frames: [PCMFrame] = []
    private var preRoll: [PCMFrame] = []
    private var silent = 0.0
    private var duration = 0.0
    private var task: Task<Void, Never>?
    private var health: Task<Void, Never>?
    private var openedAt = 0.0
    public var level: Float { isOpen ? audio?.inputLevel ?? 0 : 0 }
    public init(makeAudio: @escaping @MainActor () -> any AudioCapture) { self.makeAudio = makeAudio }
    /// The caller must check native consent/route and finish the mode/epoch
    /// transition before calling. Warming a socket never calls this method.
    public func start() throws {
        guard !isOpen else { return }
        openedAt = ProcessInfo.processInfo.systemUptime
        let audio = makeAudio()
        try audio.start(); self.audio = audio; isOpen = true; onChange?()
        task = Task { [weak self, stream = audio.frames] in
            for await frame in stream {
                guard !Task.isCancelled, let self, isOpen else { return }
                guard frame.timestamp >= openedAt else { continue }
                consume(frame)
            }
        }
        health = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(50)) } catch { return }
                guard let self, isOpen else { return }
                if audio.captureFailed { stop(); onFailure?(); return }
                onChange?()
            }
        }
    }
    /// Synchronous physical off-switch, before any asynchronous epoch cleanup.
    public func stop() {
        isOpen = false; operation &+= 1
        task?.cancel(); task = nil; health?.cancel(); health = nil
        _ = audio?.stop(); audio?.discardParkedGraph(); audio = nil
        frames = []; preRoll = []; silent = 0; duration = 0; onChange?()
    }
    // Internal deterministic PCM seam: tests exercise the same segmentation.
    func consume(_ frame: PCMFrame) {
        guard isOpen, frame.sampleRate.isFinite, frame.sampleRate > 0,
              !frame.samples.isEmpty, frame.samples.allSatisfy({ $0.isFinite }) else { return }
        if let previous = frames.last,
           abs(frame.timestamp - previous.timestamp - Double(previous.samples.count) / previous.sampleRate) > 0.01 {
            stop(); onFailure?(); return
        }
        let seconds = Double(frame.samples.count) / frame.sampleRate
        guard seconds <= 1 else { stop(); onFailure?(); return }
        let power = frame.samples.reduce(0.0) { $0 + Double($1) * Double($1) }
        let voiced = sqrt(power / Double(frame.samples.count)) >= 0.02
        if frames.isEmpty {
            preRoll.append(frame)
            while preRoll.count > 1, preRoll.reduce(0.0, { $0 + Double($1.samples.count) / $1.sampleRate }) > 0.2 {
                preRoll.removeFirst()
            }
            guard voiced else { return }
            operation &+= 1; silent = 0; duration = 0
            onBegin?(operation) // local barge-in stops playback before upload
            frames = preRoll; preRoll = []
            for prefix in frames { onFrame?(prefix, operation) }
        } else {
            frames.append(frame); onFrame?(frame, operation)
        }
        duration += seconds; silent = voiced ? 0 : silent + seconds
        if silent >= 0.6 || duration >= 119 {
            let captured = frames; frames = []; silent = 0; duration = 0
            onSubmit?(Utterance(operationID: operation, frames: captured,
                startedAt: captured[0].timestamp, endedAt: frame.timestamp + seconds))
        }
    }
}

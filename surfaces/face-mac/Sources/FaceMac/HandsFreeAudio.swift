#if os(macOS)
import Foundation
import FaceAudioKit

/// One VoiceProcessingIO graph for microphone AND reply reference audio. PTT
/// keeps its fast half-duplex graph; hands-free never starts that graph too.
@MainActor public final class HandsFreeAudio: FacePlaybackDevice {
    private let kit = FaceAudioKit(configuration: .init(echoCancellation: true, requiresEchoCancellation: true))
    public func makeCapture() -> any AudioCapture { EngineAudioCapture(source: kit, retainsUtterance: false) }
    public var onOutputChange: (@MainActor () -> Void)?
    private var baseline: UInt64 = 0
    private var scheduled: UInt64 = 0
    private var completions: [(UInt64, @MainActor () -> Void)] = []
    private var clock: Task<Void, Never>?
    public init() {}
    public var renderedFrames: Int64 { Int64(kit.renderedPlaybackFrames - baseline) }
    public func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws {
        guard kit.isRunning, frame.sampleRate == 24000,
              frame.samples.allSatisfy({ $0.isFinite && abs($0) <= 1 }) else { throw FacePlaybackError.invalidPCM }
        try kit.enqueuePlayback(frame.samples.map { Int16(max(-32768, min(32767, $0 * 32768))) })
        scheduled += UInt64(frame.samples.count); completions.append((scheduled, completion))
        guard clock == nil else { return }
        let graph = kit.graphGeneration
        clock = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(10)) } catch { return }
                guard let self else { return }
                guard kit.isRunning, !kit.captureFailed, kit.graphGeneration == graph else {
                    stop(); onOutputChange?(); return
                }
                while let next = completions.first, next.0 <= UInt64(renderedFrames) {
                    completions.removeFirst(); next.1()
                }
            }
        }
    }
    /// Stop playback only. The native capture owner alone closes the microphone.
    public func stop() {
        clock?.cancel(); clock = nil; kit.flushPlayback()
        baseline = kit.renderedPlaybackFrames; scheduled = 0; completions = []
    }
    public func flush() { stop() }
}
#endif

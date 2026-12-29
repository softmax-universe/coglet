import Foundation
import FaceMac

/// Streaming mono resampler. Keeps fractional phase across device callbacks;
/// no AVAudioEngine, audio file, microphone or provider dependencies.
public struct RealtimePCMEncoder {
    public let rate: Int
    private var phase = 0.0
    private var sourceRate: Double?
    public init(rate: Int) { precondition(rate > 0); self.rate = rate }
    public mutating func encode(_ frame: PCMFrame) -> Data {
        guard frame.sampleRate.isFinite, frame.sampleRate > 0 else { return Data() }
        if sourceRate != frame.sampleRate { phase = 0; sourceRate = frame.sampleRate }
        var result = Data()
        let step = frame.sampleRate / Double(rate)
        while phase < Double(frame.samples.count) {
            let sample = frame.samples[Int(phase)]
            let clipped = sample.isFinite ? min(1, max(-1, sample)) : 0
            let value = Int16((clipped * 32767).rounded())
            let bits = UInt16(bitPattern: value)
            result.append(UInt8(bits & 255)); result.append(UInt8(bits >> 8))
            phase += step
        }
        phase -= Double(frame.samples.count)
        return result
    }
    public static func decode(_ data: Data, rate: Int = 24_000) -> [PCMFrame] {
        guard data.count.isMultiple(of: 2), !data.isEmpty else { return [] }
        let bytes = Array(data)
        let samples = stride(from: 0, to: bytes.count, by: 2).map {
            Float(Int16(bitPattern: UInt16(bytes[$0]) | UInt16(bytes[$0 + 1]) << 8)) / 32768
        }
        // FaceSpeechSink limits individual buffers to one second.
        return stride(from: 0, to: samples.count, by: rate).map { offset in
            PCMFrame(samples: Array(samples[offset..<min(samples.count, offset + rate)]),
                     sampleRate: Double(rate), timestamp: 0)
        }
    }
}

/// Wraps the app's existing FaceAudioKit renderer, not another engine.
/// Reports native render position BEFORE stop resets the player's clock and
/// on dataPlayedBack completion, even when the Face window is hidden.
@MainActor public final class ObservedFacePlayback: FacePlaybackDevice {
    private var device: any FacePlaybackDevice
    public var onRendered: ((Int64) -> Void)?
    private var scheduled: Int64 = 0
    private var completed: Int64 = 0
    private var generation = UUID()
    public init(device: any FacePlaybackDevice) { self.device = device }
    public func selectDevice(_ replacement: any FacePlaybackDevice) {
        let changed = device.onOutputChange
        stop(); device.onOutputChange = nil
        device = replacement; device.onOutputChange = changed
    }
    public var onOutputChange: (@MainActor () -> Void)? {
        get { device.onOutputChange }
        set { device.onOutputChange = newValue }
    }
    /// Remains active until the native dataPlayedBack callback or a flush.
    public var hasPendingAudio: Bool { scheduled > completed }
    public var renderedFrames: Int64 { min(scheduled, max(completed, max(0, device.renderedFrames))) }
    public func sample() { onRendered?(renderedFrames) }
    public func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws {
        let current = generation
        scheduled += Int64(frame.samples.count)
        let end = scheduled
        do {
            try device.schedule(frame) { [weak self] in
                guard let self, generation == current else { return }
                completed = max(completed, end)
                sample(); completion()
            }
        } catch { scheduled -= Int64(frame.samples.count); throw error }
    }
    public func stop() { reset { device.stop() } }
    public func flush() { reset { device.flush() } }
    private func reset(_ halt: () -> Void) {
        sample(); generation = UUID(); halt(); scheduled = 0; completed = 0
    }
}

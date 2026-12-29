import Foundation

/// Renderer-independent, local acoustic hints, not phonemes or word timing.
public struct VoiceCues: Sendable, Equatable {
    public enum Shape: String, Sendable { case closed, open, wide, round }
    public var level: Double
    public var shape: Shape
    public var emphasis: Double
    public init(level: Double = 0, shape: Shape = .closed, emphasis: Double = 0) {
        self.level = level; self.shape = shape; self.emphasis = emphasis
    }
}

/// Constant-space O(samples) envelope/spectral-tilt estimator. No FFT, model,
/// retained PCM or network. The caller feeds at most 20 ms per analysis window.
public struct VoiceCueAnalyzer {
    private var low = 0.0
    private var previous = 0.0
    private var baseline = 0.0
    private var clock = 0.0
    private var lastPeak = -1.0
    private var peak = 0.0
    public init() {}

    public mutating func analyze(_ samples: ArraySlice<Float>, sampleRate: Double) -> VoiceCues {
        guard !samples.isEmpty, sampleRate.isFinite, sampleRate > 0 else { return VoiceCues() }
        let duration = Double(samples.count) / sampleRate
        let alpha = 1 - exp(-2 * .pi * 700 / sampleRate)
        var energy = 0.0, bass = 0.0, difference = 0.0
        for sample in samples {
            let x = sample.isFinite ? Double(sample) : 0
            low += alpha * (x - low)
            energy += x * x; bass += low * low
            difference += (x - previous) * (x - previous); previous = x
        }
        let rms = sqrt(energy / Double(samples.count))
        // Fixed noise floor deliberately avoids learning a voice/noise profile.
        let level = min(1, max(0, (rms - 0.008) * 4))
        let shape: VoiceCues.Shape
        if level == 0 { shape = .closed }
        else if difference / max(energy, 1e-12) > 0.7 { shape = .wide }
        else if bass / max(energy, 1e-12) > 0.72 { shape = .round }
        else { shape = .open }
        clock += duration
        peak *= exp(-duration / 0.12)
        // At most one accent every 350 ms, including during a sustained vowel.
        if rms > 0.06, rms > baseline * 1.65 + 0.025, clock - lastPeak >= 0.35 {
            lastPeak = clock; peak = min(1, rms * 3)
        }
        baseline += (1 - exp(-duration / 0.12)) * (rms - baseline)
        return VoiceCues(level: level, shape: shape, emphasis: peak)
    }
}

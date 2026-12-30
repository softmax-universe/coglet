/// Per-view GPU budget feedback, independent of Metal and the selected bear.
/// Trimmed 20-frame windows reject isolated spikes; the dead band and small
/// steps avoid chasing load noise. Missing timings do not advance a window.
struct AdaptiveRenderScale {
    private(set) var scale = 1.0
    static let minimumScale = 0.65
    private var samples: [Double] = []

    mutating func record(gpuSeconds: Double?) {
        guard let seconds = gpuSeconds, seconds.isFinite, seconds > 0 else { return }
        samples.append(seconds)
        guard samples.count == 20 else { return }
        let sorted = samples.sorted()
        let mean = sorted.dropFirst().dropLast().reduce(0, +) / 18
        samples.removeAll(keepingCapacity: true)
        // Aim near 1 ms, with a deliberately wide recovery/slowdown dead band.
        if mean > 0.00115 {
            scale = max(Self.minimumScale, scale - 0.1)
        } else if mean < 0.00075 {
            scale = min(1, scale + 0.05)
        }
    }
}

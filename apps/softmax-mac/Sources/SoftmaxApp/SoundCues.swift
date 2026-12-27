import AppKit

/// Short synthesized cues; retained for playback, system volume/mute are respected.
/// The controller invokes start only after audio.start succeeds, never on a render.
@MainActor final class SoundCues {
    enum Cue { case start, submit, error, agentLaunch, agentDone, agentNeedsYou, drawing }
    private var current: NSSound?
    var isPlaying: Bool { current?.isPlaying == true || workSound?.isPlaying == true }
    /// Async work cues are optional (Audio settings) and subtle.
    var workCuesEnabled = true
    /// True while realtime speech is rendering; work cues duck under it.
    var speechActive = false
    /// "Play sound cues", read at every play so a change applies to the next cue.
    private let soundCuesEnabled: () -> Bool
    private let output: (NSSound) -> Void
    init(soundCuesEnabled: @escaping () -> Bool = { UserDefaults.standard.bool(forKey: "talkStartSound") },
         output: @escaping (NSSound) -> Void = { $0.play() }) {
        self.soundCuesEnabled = soundCuesEnabled
        self.output = output
    }
    func play(_ cue: Cue) {
        switch cue {
        case .agentLaunch, .agentDone, .agentNeedsYou:
            guard workCuesEnabled else { return }
            // Never cut off a speech cue or the voice; duck to near-silence instead.
            playTones(work(cue), volume: speechActive ? 0.06 : 0.18, interrupt: false)
            return
        case .start, .submit, .error, .drawing:
            guard soundCuesEnabled() else { return }
        }
        current?.stop()
        let duration = cue == .start ? 0.07 : cue == .submit ? 0.08 : 0.10
        let count = Int(44_100 * duration)
        var samples = Data()
        for i in 0..<count {
            let t = Double(i) / 44_100
            let fraction = Double(i) / Double(count)
            let frequency = cue == .start ? 420 + 320 * fraction : cue == .submit ? (fraction < 0.5 ? 520.0 : 380.0) : 220.0
            let envelope = sin(.pi * fraction)
            // Quiet pencil-like double-frequency rustle, not a notification tone.
            let wave = cue == .drawing ? sin(2 * .pi * 1700 * t) * sin(2 * .pi * 2399 * t) : sin(2 * .pi * frequency * t)
            let amplitude = cue == .drawing ? 300.0 : 1800.0
            var sample = Int16(wave * envelope * amplitude).littleEndian
            withUnsafeBytes(of: &sample) { samples.append(contentsOf: $0) }
        }
        var wav = Data("RIFF".utf8)
        func append<T: FixedWidthInteger>(_ number: T) { var n = number.littleEndian; withUnsafeBytes(of: &n) { wav.append(contentsOf: $0) } }
        append(UInt32(36 + samples.count)); wav.append(Data("WAVEfmt ".utf8))
        append(UInt32(16)); append(UInt16(1)); append(UInt16(1)); append(UInt32(44_100)); append(UInt32(88_200))
        append(UInt16(2)); append(UInt16(16)); wav.append(Data("data".utf8)); append(UInt32(samples.count)); wav.append(samples)
        current = NSSound(data: wav); current?.volume = 0.35
        if let current { output(current) }
    }

    private func work(_ cue: Cue) -> [(Double, Double)] {
        switch cue {
        case .agentLaunch: [(660, 0.05), (880, 0.05)]
        case .agentDone: [(880, 0.05), (660, 0.07)]
        default: [(520, 0.06), (520, 0.06)]  // agentNeedsYou: gentle double tap
        }
    }
    private var workSound: NSSound?
    /// System mute/volume apply because NSSound plays on the default output.
    private func playTones(_ tones: [(Double, Double)], volume: Float, interrupt: Bool) {
        if !interrupt, workSound?.isPlaying == true { return }
        var samples = Data()
        for (frequency, duration) in tones {
            let count = Int(44_100 * duration)
            for i in 0..<count {
                let fraction = Double(i) / Double(count)
                var sample = Int16(sin(2 * .pi * frequency * Double(i) / 44_100) * sin(.pi * fraction) * 1400).littleEndian
                withUnsafeBytes(of: &sample) { samples.append(contentsOf: $0) }
            }
        }
        var wav = Data("RIFF".utf8)
        func append<T: FixedWidthInteger>(_ number: T) { var n = number.littleEndian; withUnsafeBytes(of: &n) { wav.append(contentsOf: $0) } }
        append(UInt32(36 + samples.count)); wav.append(Data("WAVEfmt ".utf8))
        append(UInt32(16)); append(UInt16(1)); append(UInt16(1)); append(UInt32(44_100)); append(UInt32(88_200))
        append(UInt16(2)); append(UInt16(16)); wav.append(Data("data".utf8)); append(UInt32(samples.count)); wav.append(samples)
        workSound = NSSound(data: wav); workSound?.volume = volume; workSound?.play()
    }
}

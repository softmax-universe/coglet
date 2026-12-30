import XCTest
@testable import FaceMac

final class VoiceCueTests: XCTestCase {
    private func tone(_ frequency: Double, amplitude: Double = 0.2) -> [Float] {
        (0..<480).map { Float(amplitude * sin(2 * .pi * frequency * Double($0) / 24000)) }
    }
    func testSilenceVowelAndHiss() {
        var analyzer = VoiceCueAnalyzer()
        XCTAssertEqual(analyzer.analyze(Array(repeating: Float(0), count: 480)[...], sampleRate: 24000), VoiceCues())
        let vowel = analyzer.analyze(tone(220)[...], sampleRate: 24000)
        XCTAssertEqual(vowel.shape, .round)
        XCTAssertGreaterThan(vowel.level, 0)
        let open = analyzer.analyze(tone(1300)[...], sampleRate: 24000)
        XCTAssertEqual(open.shape, .open)
        // Deterministic high-pass noise, not a recorded voice.
        var seed: UInt32 = 7
        var previous: Float = 0
        let noise: [Float] = (0..<480).map { _ in
            seed = seed &* 1664525 &+ 1013904223
            let value = Float(seed >> 16) / 65535 * 0.2 - 0.1
            defer { previous = value }
            return value - previous
        }
        let hiss = analyzer.analyze(noise[...], sampleRate: 24000)
        XCTAssertEqual(hiss.shape, .wide)
        XCTAssertEqual(analyzer.analyze(Array(repeating: Float(0), count: 480)[...], sampleRate: 24000).shape, .closed)
    }
    func testStressRateLimitAndDecay() {
        var analyzer = VoiceCueAnalyzer()
        var peaks: [Int] = []
        var last = 0.0
        for i in 0..<100 {
            let samples = tone(220, amplitude: i % 20 < 3 ? 0.6 : 0.01)
            let cues = analyzer.analyze(samples[...], sampleRate: 24000)
            if cues.emphasis > last + 0.01 { peaks.append(i) }
            last = cues.emphasis
        }
        XCTAssertGreaterThanOrEqual(peaks.count, 4)
        for (a, b) in zip(peaks, peaks.dropFirst()) { XCTAssertGreaterThanOrEqual(b - a, 17) }
        for _ in 0..<50 { last = analyzer.analyze(Array(repeating: Float(0), count: 480)[...], sampleRate: 24000).emphasis }
        XCTAssertLessThan(last, 0.001)
    }
    @MainActor func testRenderedCursorNotArrivalAndStopClears() async throws {
        let device = CueDevice()
        let sink = FaceSpeechSink(device: device)
        let token = sink.begin()
        try sink.enqueue(PCMFrame(samples: tone(220) + Array(repeating: Float(0), count: 480), sampleRate: 24000, timestamp: 0), token: token)
        sink.tick(); XCTAssertEqual(sink.cues.shape, .closed)
        device.renderedFrames = 1; sink.tick(); XCTAssertEqual(sink.cues.shape, .round)
        device.renderedFrames = 480; sink.tick(); XCTAssertEqual(sink.cues.shape, .closed)
        sink.stop(); XCTAssertEqual(sink.cues, VoiceCues())
    }
    func testSustainedVowelDoesNotKeepNodding() {
        var analyzer = VoiceCueAnalyzer()
        let samples = tone(220)
        var last = 0.0
        for _ in 0..<100 { last = analyzer.analyze(samples[...], sampleRate: 24000).emphasis }
        XCTAssertLessThan(last, 0.001)
    }
    func testFrameCost() {
        let samples = tone(220)
        var analyzer = VoiceCueAnalyzer()
        var checksum = 0.0
        let start = Date()
        for _ in 0..<10000 { checksum += analyzer.analyze(samples[...], sampleRate: 24000).level }
        print("VoiceCueAnalyzer: \(Date().timeIntervalSince(start) * 1e6 / 10000) us / 480-sample 20-ms frame; checksum \(checksum)")
        XCTAssertGreaterThan(checksum, 0)
    }
}

@MainActor private final class CueDevice: FacePlaybackDevice {
    var renderedFrames: Int64 = 0
    func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws {}
    func stop() { renderedFrames = 0 }
}

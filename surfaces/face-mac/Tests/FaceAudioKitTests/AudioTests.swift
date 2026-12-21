import Testing
import AVFoundation
import CAudioRing
import Dispatch
@testable import FaceAudioKit

@Test func ringWrapOverflowAndDiscard() throws {
    let ring = try PCMQueue(capacity: 4)
    #expect([Int16(1), 2, 3].withUnsafeBufferPointer { ring.write($0) })
    #expect(![Int16(4), 5].withUnsafeBufferPointer { ring.write($0) })
    var out = [Int16](repeating: 0, count: 2)
    #expect(out.withUnsafeMutableBufferPointer { fa_read(ring.raw, $0.baseAddress, 2) } == 2)
    #expect(out == [1, 2])
    #expect([Int16(4), 5, 6].withUnsafeBufferPointer { ring.write($0) })
    var all = [Int16](repeating: 0, count: 4)
    #expect(all.withUnsafeMutableBufferPointer { fa_read(ring.raw, $0.baseAddress, 4) } == 4)
    #expect(all == [3, 4, 5, 6])
    #expect([Int16(7), 8].withUnsafeBufferPointer { ring.write($0) })
    ring.flush()
    #expect(all.withUnsafeMutableBufferPointer { fa_read(ring.raw, $0.baseAddress, 4) } == 0)
    #expect([Int16(9)].withUnsafeBufferPointer { ring.write($0) })
    #expect(all.withUnsafeMutableBufferPointer { fa_read(ring.raw, $0.baseAddress, 4) } == 1)
    #expect(all[0] == 9)
}

@Test func concurrentSPSC() throws {
    let ring = try PCMQueue(capacity: 128)
    let group = DispatchGroup()
    group.enter()
    DispatchQueue.global().async {
        for i in 0..<100000 {
            var sample = Int16(i % 30000)
            while !withUnsafePointer(to: &sample, { fa_write(ring.raw, $0, 1) }) { }
        }
        group.leave()
    }
    for i in 0..<100000 {
        var sample: Int16 = -1
        while withUnsafeMutablePointer(to: &sample, { fa_read(ring.raw, $0, 1) }) == 0 { }
        #expect(sample == Int16(i % 30000))
    }
    group.wait()
}

@Test func playbackGenerationFlushAndPosition() throws {
    let ring = try PCMQueue(capacity: 8)
    #expect([Int16(16384), -16384].withUnsafeBufferPointer { ring.write($0) })
    var out = [Float](repeating: 99, count: 4)
    #expect(out.withUnsafeMutableBufferPointer { fa_render(ring.raw, $0.baseAddress, 4, 1) } == 2)
    #expect(out == [0.5, -0.5, 0, 0])
    #expect(fa_played(ring.raw) == 2)
    let g = fa_generation(ring.raw)
    #expect([Int16(1000), 1000].withUnsafeBufferPointer { ring.write($0) })
    ring.flush()
    #expect(fa_generation(ring.raw) != g)
    #expect(out.withUnsafeMutableBufferPointer { fa_render(ring.raw, $0.baseAddress, 4, 1) } == 0)
    #expect(out == [0, 0, 0, 0])
    #expect(fa_played(ring.raw) == 2)
    #expect([Int16(16384)].withUnsafeBufferPointer { ring.write($0) })
    fa_gain(ring.raw, 0.25)
    #expect(out.withUnsafeMutableBufferPointer { fa_render(ring.raw, $0.baseAddress, 4, 1) } == 1)
    #expect(out[0] == 0.125)
}

@Test func overlappingFlushPreservesNewUtterance() throws {
    let ring = try PCMQueue(capacity: 8)
    let generation = fa_generation(ring.raw)
    ring.flush()
    #expect([Int16(16384)].withUnsafeBufferPointer { ring.write($0) })
    var out = [Float](repeating: 99, count: 4)
    #expect(out.withUnsafeMutableBufferPointer {
        fa_render_generation(ring.raw, $0.baseAddress, 4, 1, generation)
    } == 0)
    #expect(out == [0, 0, 0, 0])
    #expect(out.withUnsafeMutableBufferPointer { fa_render(ring.raw, $0.baseAddress, 4, 1) } == 1)
    #expect(out[0] == 0.5)
}

@Test func conversion48kStereoTo24kMonoPCM16() throws {
    let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 2))
    let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 4800))
    buffer.frameLength = 4800
    for ch in 0..<2 { for i in 0..<4800 { buffer.floatChannelData![ch][i] = 0.25 } }
    let converter = try CaptureConverter(format: format)
    var samples: [Int16] = []
    for _ in 0..<4 { samples.append(contentsOf: try converter.convert(buffer)) }
    #expect(samples.count > 9000)
    #expect(samples.count <= 9600)
    #expect(samples.suffix(100).allSatisfy { abs(Int($0) - 8192) < 20 })
}

// Build on the same actor as start(), then invoke the production blocks off it.
// No engine/hardware/permission is involved, but neither callback is faked.
@Test @MainActor func productionCallbacksRunOffMainActor() async throws {
    let capture = try PCMQueue(capacity: 24000)
    let playback = try PCMQueue(capacity: 8)
    let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 2))
    let tap = try AudioCallbacks.tap(capture: capture, format: format)
    let render = AudioCallbacks.render(playback: playback)
    #expect([Int16(16384), -16384].withUnsafeBufferPointer { playback.write($0) })

    try await Task.detached {
        dispatchPrecondition(condition: .notOnQueue(.main))
        // Erase to the SDK block aliases exactly as at AVFoundation installation.
        let sdkRender: AVAudioSourceNodeRenderBlock = render
        let sdkTap: AVAudioNodeTapBlock = tap
        let outputFormat = try #require(AVAudioFormat(standardFormatWithSampleRate: 24000, channels: 1))
        let output = try #require(AVAudioPCMBuffer(pcmFormat: outputFormat, frameCapacity: 4))
        output.frameLength = 4
        var silence = ObjCBool(true)
        var timestamp = AudioTimeStamp()
        let status = sdkRender(&silence, &timestamp, 4, output.mutableAudioBufferList)
        #expect(status == noErr)
        #expect(!silence.boolValue)
        #expect(Array(UnsafeBufferPointer(start: output.floatChannelData![0], count: 4)) == [0.5, -0.5, 0, 0])
        #expect(fa_played(playback.raw) == 2)
        let underrun = sdkRender(&silence, &timestamp, 4, output.mutableAudioBufferList)
        #expect(underrun == noErr && silence.boolValue)
        #expect(Array(UnsafeBufferPointer(start: output.floatChannelData![0], count: 4)) == [0, 0, 0, 0])

        let inputFormat = try #require(AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 2))
        let input = try #require(AVAudioPCMBuffer(pcmFormat: inputFormat, frameCapacity: 4800))
        input.frameLength = 4800
        for ch in 0..<2 { for i in 0..<4800 { input.floatChannelData![ch][i] = 0.25 } }
        for _ in 0..<4 { sdkTap(input, AVAudioTime(sampleTime: 0, atRate: 48000)) }
        #expect(!fa_failed(capture.raw))
        var samples = [Int16](repeating: 0, count: 24000)
        let count = samples.withUnsafeMutableBufferPointer { fa_read(capture.raw, $0.baseAddress, $0.count) }
        #expect(count > 9000 && count <= 9600)
        #expect(samples[(count - 100)..<count].allSatisfy { abs(Int($0) - 8192) < 20 })
        #expect(fa_peak(capture.raw) > 0.24)
    }.value
}

// Inspect the real engine without starting hardware I/O or requiring microphone
// permission. The helper must not trigger the mixer's lazy graph connection.
@Test @MainActor func outputFormatCaptureDoesNotTouchMainMixer() throws {
    let engine = AVAudioEngine()
    #expect(!engine.attachedNodes.contains { $0 is AVAudioMixerNode })
    let before = engine.outputNode.outputFormat(forBus: 0)
    let captured = try AudioOutputFormat.capture(from: engine, useAEC: false)
    #expect(captured == before)
    #expect(!engine.attachedNodes.contains { $0 is AVAudioMixerNode })
    let mixer = engine.mainMixerNode
    #expect(engine.attachedNodes.contains(mixer))
    #expect(captured == before)
}

@Test @MainActor func invalidOutputFormatRefusesConnection() throws {
    // Each dimension independently invalid, plus the observed VPIO 0/0 format.
    for (rate, channels) in [(0.0, AVAudioChannelCount(2)), (48000.0, 0), (0.0, 0)] {
        let format = try #require(AVAudioFormat(commonFormat: .pcmFormatFloat32,
                                               sampleRate: rate, channels: channels, interleaved: false))
        let engine = AVAudioEngine()
        #expect {
            try AudioOutputFormat.validate(format)
        } throws: { error in
            if case FaceAudioError.aecUnavailable = error { return true }
            return false
        }
        #expect {
            try AudioOutputFormat.connect(format, in: engine)
        } throws: { error in
            if case FaceAudioError.aecUnavailable = error { return true }
            return false
        }
        // A refusal happens before even accessing the mixer, let alone connect.
        #expect(!engine.attachedNodes.contains { $0 is AVAudioMixerNode })
    }
    let valid = try #require(AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 2))
    try AudioOutputFormat.validate(valid)
}

@Test func energyHangover() {
    var vad = EnergyVAD()
    let quiet = vad.process([Int16](repeating: 0, count: 2400))
    let voice = vad.process([Int16](repeating: 5000, count: 2400))
    let tail = vad.process([Int16](repeating: 0, count: 2400))
    let expired = vad.process([Int16](repeating: 0, count: 2400))
    #expect(!quiet && voice && tail && !expired)
}

@MainActor final class FakeEngine: DuplexEngine {
    var stopped = false
    var fail = false
    var changed: (@MainActor @Sendable () -> Void)?
    var configuration: AudioConfiguration?
    func start(configuration: AudioConfiguration, capture: PCMQueue, playback: PCMQueue,
               changed: @escaping @MainActor @Sendable () -> Void) throws {
        self.configuration = configuration; self.changed = changed
        if fail { throw FaceAudioError.aecUnavailable }
    }
    func stop() { stopped = true }
}

@Test @MainActor func configurationRebuildIgnoresStaleGraphAndFailsClosed() throws {
    var graphs: [FakeEngine] = []
    let kit = FaceAudioKit(factory: {
        let graph = FakeEngine(); graphs.append(graph); return graph
    }, permission: { true })
    try kit.startCapture()
    let firstGeneration = kit.graphGeneration
    try kit.enqueuePlayback([1, 2])
    graphs[0].changed?()
    #expect(graphs.count == 2)
    #expect(graphs[0].stopped)
    #expect(kit.graphGeneration > firstGeneration)
    graphs[0].changed?()
    #expect(graphs.count == 2)
    try kit.selectDevices(.init(inputUID: "mic", outputUID: "speaker", echoCancellation: false))
    #expect(graphs.count == 3)
    #expect(graphs[2].configuration == .init(inputUID: "mic", outputUID: "speaker", echoCancellation: false))
    kit.stopCapture()
    graphs[2].changed?()
    #expect(!kit.isRunning)
    #expect(graphs.count == 3)
    let failed = FakeEngine(); failed.fail = true
    let bad = FaceAudioKit(factory: { failed }, permission: { true })
    #expect(throws: (any Error).self) { try bad.startCapture() }
    #expect(!bad.isRunning)
    #expect(failed.stopped)
    var rebuilds = 0
    let initial = FakeEngine()
    let recovery = FaceAudioKit(factory: {
        rebuilds += 1
        return rebuilds == 1 ? initial : failed
    }, permission: { true })
    try recovery.startCapture()
    initial.changed?()
    #expect(!recovery.isRunning)
    #expect(recovery.lastError != nil)
    initial.changed?()
    #expect(rebuilds == 2)
    let denied = FaceAudioKit(factory: { FakeEngine() }, permission: { false })
    #expect(throws: (any Error).self) { try denied.startCapture() }
}

@MainActor final class ResumableEngine: DuplexEngine {
    var starts = 0, pauses = 0, resumes = 0, stops = 0
    var micOpen = false
    var capture: PCMQueue?
    var canResume = true
    func start(configuration: AudioConfiguration, capture: PCMQueue, playback: PCMQueue,
               changed: @escaping @MainActor @Sendable () -> Void) throws {
        starts += 1; micOpen = true; self.capture = capture
    }
    func pause() { pauses += 1; micOpen = false }
    func resume() throws { resumes += 1; micOpen = true }
    func stop() { stops += 1; micOpen = false }
}

@Test @MainActor func stoppedCaptureParksGraphWithMicClosedAndResumesWithoutRebuild() throws {
    var builds = 0
    let engine = ResumableEngine()
    let kit = FaceAudioKit(factory: { builds += 1; return engine }, permission: { true })
    try kit.startCapture()
    #expect(engine.micOpen)
    kit.stopCapture()
    #expect(!engine.micOpen && engine.pauses == 1 && engine.stops == 0 && kit.hasParkedGraph)
    let generation = kit.graphGeneration
    try kit.startCapture()
    #expect(builds == 1 && engine.starts == 1 && engine.resumes == 1 && engine.micOpen)
    #expect(kit.graphGeneration > generation && kit.isRunning)
    kit.stopCapture(); kit.releaseParkedGraph()
    #expect(engine.stops == 1 && !kit.hasParkedGraph)
}

@Test @MainActor func nonResumableCaptureRebuildsGraphOnNextPress() throws {
    var graphs: [ResumableEngine] = []
    let kit = FaceAudioKit(factory: {
        let engine = ResumableEngine()
        engine.canResume = false // Bluetooth HFP cannot retain SCO across pause.
        graphs.append(engine)
        return engine
    }, permission: { true })
    try kit.startCapture()
    kit.stopCapture()
    #expect(!kit.hasParkedGraph)
    #expect(graphs[0].stops == 1 && graphs[0].pauses == 0 && !graphs[0].micOpen)
    try kit.startCapture()
    #expect(graphs.count == 2 && kit.isRunning)
    #expect(graphs[0].resumes == 0)
    #expect(graphs[1].starts == 1 && graphs[1].resumes == 0 && graphs[1].micOpen)
    kit.stopCapture()
}

@Test func captureOnlyConfigurationIsOptInAndDuplexDefaultsUnchanged() {
    let duplex = AudioConfiguration()
    #expect(duplex.echoCancellation && !duplex.captureOnly)
    let ptt = AudioConfiguration(echoCancellation: false, captureOnly: true)
    #expect(!ptt.echoCancellation && ptt.captureOnly)
    #expect(ptt != duplex)
    // Existing positional-style callers keep duplex semantics.
    #expect(!AudioConfiguration(inputUID: "mic", outputUID: "speaker", echoCancellation: false).captureOnly)
}

@Test @MainActor func captureOnlyGraphParksWithMicClosedAndResumesWithoutRebuild() throws {
    var graphs: [ResumableEngine] = []
    let kit = FaceAudioKit(configuration: .init(echoCancellation: false, captureOnly: true), factory: {
        let engine = ResumableEngine(); graphs.append(engine); return engine
    }, permission: { true })
    #expect(kit.configuration.captureOnly)
    try kit.startCapture()
    #expect(graphs.count == 1 && graphs[0].micOpen)
    kit.stopCapture()
    #expect(!graphs[0].micOpen && graphs[0].pauses == 1 && kit.hasParkedGraph)
    try kit.startCapture()
    #expect(graphs.count == 1 && graphs[0].resumes == 1 && graphs[0].micOpen)
    kit.stopCapture(); kit.releaseParkedGraph()
    #expect(graphs[0].stops == 1 && !kit.hasParkedGraph)
}

@Test @MainActor func captureWriteNotifiesObserverWithoutPolling() async throws {
    let engine = ResumableEngine()
    let kit = FaceAudioKit(factory: { engine }, permission: { true })
    var wakeups = 0
    kit.observeCapture { wakeups += 1 }
    try kit.startCapture()
    let queue = try #require(engine.capture)
    queue.onWrite?()
    queue.onWrite?()
    try await Task.sleep(for: .milliseconds(50))
    #expect(wakeups >= 1)
    kit.stopCapture(); kit.releaseParkedGraph()
}

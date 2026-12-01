#if os(macOS)
import XCTest
@testable import FaceAcoustic
@testable import FaceAudioKit
import FaceMac

@MainActor private final class DiagnosticCaptureGraph: DuplexEngine {
    var starts = 0
    func start(configuration: AudioConfiguration, capture: PCMQueue, playback: PCMQueue,
               changed: @escaping @MainActor @Sendable () -> Void) throws { starts += 1 }
    func stop() {}
}

final class CaptureProgressTests: XCTestCase {
    func testStarvationIsVisibleDespiteHealthyLifecycleAcrossReusedKit() async throws {
        try await MainActor.run {
            let graph = DiagnosticCaptureGraph()
            let kit = FaceAudioKit(factory: { graph }, permission: { true })
            let tap = TapDuplex(inner: NativeFaceDuplex(kit: kit))
            for _ in 0..<3 {
                try tap.start()
                tap.beginRun(); let began = nowNS()
                for _ in 0..<100 { XCTAssertTrue(tap.readCapture().isEmpty) }
                let result = tap.progress(since: began)
                XCTAssertEqual(result["captured_frames"] as? Int, 0)
                XCTAssertEqual(result["nonempty_drains"] as? Int, 0)
                XCTAssertEqual(result["running"] as? Bool, true)
                XCTAssertEqual(result["capture_failed"] as? Bool, false)
                XCTAssertNil(result["first_drain_ms"])
                XCTAssertEqual(result["max_drain_gap_ms"] as? Double, result["observation_ms"] as? Double)
                tap.stop()
            }
            XCTAssertEqual(graph.starts, 3)
        }
    }

    func testDrainSummaryAndBeginRunResetDoNotRetainPriorSamples() async {
        await MainActor.run {
            let tap = TapDuplex(inner: NativeFaceDuplex(kit: FaceAudioKit()))
            let began = nowNS()
            tap.samples = [Int16](repeating: 0, count: 240)
            tap.batches = [(began, 120), (began + 1, 120)]
            let result = tap.progress(since: began)
            XCTAssertEqual(result["captured_frames"] as? Int, 240)
            XCTAssertEqual(result["nonempty_drains"] as? Int, 2)
            XCTAssertNotNil(result["first_drain_ms"])
            XCTAssertNotNil(result["last_drain_ms"])
            tap.beginRun()
            XCTAssertEqual(tap.progress(since: nowNS())["captured_frames"] as? Int, 0)
            XCTAssertTrue(tap.batches.isEmpty)
        }
    }
}
#endif

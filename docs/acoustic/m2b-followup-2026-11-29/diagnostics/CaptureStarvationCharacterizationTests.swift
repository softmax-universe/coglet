#if os(macOS)
import XCTest
@testable import FaceAudioKit
@testable import FaceMac

// Diagnostic characterization, NOT a production acceptance test or a fix.
// Installed temporarily into FaceMacTests to exercise the real kit/duplex code
// without opening hardware, requesting permission, or playing sound.
@MainActor private final class StarvedCaptureGraph: DuplexEngine {
    var starts = 0
    func start(configuration: AudioConfiguration, capture: PCMQueue, playback: PCMQueue,
               changed: @escaping @MainActor @Sendable () -> Void) throws {
        starts += 1
        // No callback writes capture frames, but start itself succeeds.
    }
    func stop() {}
}
final class CaptureStarvationCharacterizationTests: XCTestCase {
    func testNoCaptureCallbacksLeaveLifecycleAndFailureFlagsHealthy() async throws {
        try await MainActor.run {
            let graph = StarvedCaptureGraph()
            let kit = FaceAudioKit(factory: { graph }, permission: { true })
            let duplex = NativeFaceDuplex(kit: kit)
            try duplex.start()
            let generation = duplex.generation
            for _ in 0..<100 {
                XCTAssertTrue(duplex.readCapture().isEmpty)
                XCTAssertTrue(duplex.isRunning)
                XCTAssertFalse(duplex.captureFailed)
                XCTAssertEqual(duplex.generation, generation)
            }
            XCTAssertEqual(graph.starts, 1)
            duplex.stop()
            XCTAssertFalse(duplex.isRunning)
        }
    }
}
#endif

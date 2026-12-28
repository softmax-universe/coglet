import XCTest
@testable import FaceMac

@MainActor
final class FaceCaptureParkedGraphTests: XCTestCase, @unchecked Sendable {
    func testDiscardAfterEmptyCaptureReleasesParkedGraphAndNextStartBuildsAnew() async throws {
        let source = ParkingPCMSource()
        let capture = EngineAudioCapture(source: source, automaticPolling: false)
        try capture.start()
        XCTAssertTrue(capture.stop().isEmpty)
        XCTAssertTrue(source.parked, "stopping alone keeps the graph for the next press")
        capture.discardParkedGraph()
        XCTAssertFalse(source.parked)
        try capture.start()
        XCTAssertEqual(source.builds, 2)
        source.samples = [8192]
        XCTAssertEqual(capture.stop().first?.samples, [0.25])
    }
}

/// Parks its graph on stop and reuses it on the next start, like FaceAudioKit.
@MainActor private final class ParkingPCMSource: CapturePCMSource {
    var isRunning = false
    var graphGeneration: UInt64 = 0
    var captureFailed = false
    var inputPeak: Float { 0 }
    var samples: [Int16] = []
    var parked = false
    var builds = 0
    func startCapture() throws {
        if !parked { builds += 1 }
        parked = false; isRunning = true; graphGeneration += 1
    }
    func stopCapture() {
        if isRunning { parked = true }
        isRunning = false; samples = []
    }
    func releaseParkedGraph() { parked = false }
    func readCapture(maximumFrames: Int) -> [Int16] {
        let result = Array(samples.prefix(maximumFrames))
        samples.removeFirst(result.count)
        return result
    }
}

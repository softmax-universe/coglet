import XCTest
@testable import FaceMac

@MainActor final class LingerTests: XCTestCase {
    func testHoldKeepsItRunningAndTheLastReleaseEndsItOnce() async throws {
        var ends = 0
        let linger = Linger(for: .milliseconds(50)) { ends += 1 }
        linger.release(); linger.release() // One sentence ends with several stops.
        linger.hold()                      // The next sentence starts in time.
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(ends, 0)
        linger.release(); linger.release()
        XCTAssertEqual(ends, 0)
        for _ in 0..<100 where ends == 0 { try await Task.sleep(for: .milliseconds(20)) }
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(ends, 1)
    }
}

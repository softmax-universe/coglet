import XCTest
@testable import SoftmaxCore

final class BoundedProcessTests: XCTestCase {
    func testCancellingKillsTheProgramAndACancelledCallerStartsNone() async throws {
        let echoed = await BoundedProcess.run("/bin/echo", ["hi"])
        XCTAssertEqual(echoed, "hi\n")
        let started = Date()
        let sleeping = Task { await BoundedProcess.run("/bin/sleep", ["30"]) }
        try await Task.sleep(for: .milliseconds(200))
        sleeping.cancel()
        let slept = await sleeping.value
        XCTAssertNil(slept)
        let late = await BoundedProcess.run("/bin/sleep", ["30"], seconds: 0.2)
        XCTAssertNil(late)
        XCTAssertLessThan(Date().timeIntervalSince(started), 10)
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let refused = Task { () -> String? in
            while !Task.isCancelled { await Task.yield() }
            return await BoundedProcess.run("/usr/bin/touch", [file.path])
        }
        refused.cancel()
        _ = await refused.value
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
    }
}

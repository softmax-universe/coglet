import XCTest
#if canImport(SoftmaxScreen)
@testable import SoftmaxScreen
#endif

final class ScreenChangeLogTests: XCTestCase {
    private func hashes(changing pixels: [(Int, Int)] = []) -> [UInt64] {
        var frame = [UInt8](repeating: 0, count: 320 * 200 * 4)
        for (x, y) in pixels { frame[(y * 320 + x) * 4] = 255 }
        return frame.withUnsafeBytes {
            ScreenTileHash.hashes($0, width: 320, height: 200, bytesPerRow: 320 * 4)
        }
    }

    /// A frame, and the later look at the screen that lets it count.
    private func see(_ log: inout ScreenChangeLog, _ hashes: [UInt64], at: TimeInterval) {
        log.add(hashes, at: at)
        log.check(at: at + ScreenChangeLog.settledAfter, hidden: false)
    }

    func testOnlyTheTouchedTilesChange() {
        let before = hashes(), after = hashes(changing: [(319, 199)])
        XCTAssertEqual(before.count, 160)
        XCTAssertEqual(before.indices.filter { before[$0] != after[$0] }, [159])
        let short = [UInt8](repeating: 0, count: 16)
        XCTAssertEqual(short.withUnsafeBytes {
            ScreenTileHash.hashes($0, width: 320, height: 200, bytesPerRow: 1280)
        }, [])
    }

    func testChangesAreJoinedBoundedAndForgotten() {
        var log = ScreenChangeLog()
        log.setFront((app: "Editor", title: "a.txt"), at: 0)
        see(&log, hashes(), at: 0)
        see(&log, hashes(), at: 5)
        XCTAssertEqual(log.changes.map { $0.tiles.count }, [0], "only the window transition so far")
        see(&log, hashes(changing: [(0, 0)]), at: 10)
        see(&log, hashes(changing: [(319, 199)]), at: 10.5)
        XCTAssertEqual(log.changes.count, 2)
        XCTAssertEqual(log.changes.last?.tiles, [0, 159])
        XCTAssertEqual(log.changes.last?.box.width, 100)
        for step in 0..<200 {
            see(&log, hashes(changing: step.isMultiple(of: 2) ? [(0, 0)] : []), at: 20 + Double(step) * 2)
        }
        XCTAssertEqual(log.changes.count, ScreenChangeLog.capacity)
        XCTAssertEqual(log.since(3, now: 418).count, 2)
        see(&log, hashes(changing: [(0, 0)]), at: 2000)
        XCTAssertEqual(log.changes.count, 1, "older than ten minutes")
    }

    func testAnIdleWatchForgetsWhatIsTooOld() {
        var log = ScreenChangeLog()
        log.setFront((app: "Editor", title: "secret.txt"), at: 0)
        log.check(at: ScreenChangeLog.settledAfter, hidden: false)
        log.expire(now: ScreenChangeLog.keptFor)
        XCTAssertEqual(log.changes.count, 1)
        log.expire(now: ScreenChangeLog.keptFor + 1)
        XCTAssertEqual(log.changes, [], "no new change was needed")
    }

    func testATitleThatTurnsPrivateShortlyAfterIsNeverRecorded() {
        var log = ScreenChangeLog()
        log.setFront((app: "Safari", title: "Bank statement"), at: 0)
        XCTAssertEqual(log.changes, [], "not before a later look")
        log.check(at: 0.9, hidden: false)
        XCTAssertEqual(log.changes, [])
        // The next poll finds the private marker.
        log.setFront(nil, at: 1.1)
        log.check(at: 5, hidden: false)
        XCTAssertEqual(log.changes, [])
        log.setFront((app: "Editor", title: "a"), at: 6)
        log.check(at: 7, hidden: false)
        XCTAssertEqual(log.changes.map { $0.title }, ["a"])
    }

    func testAPrivateWindowThatAppearsWhileWatchingLeavesNoChange() {
        var log = ScreenChangeLog()
        log.setFront((app: "Editor", title: "a"), at: 0)
        see(&log, hashes(), at: 0)
        // It shows before its title says that it is private.
        log.add(hashes(changing: [(0, 0)]), at: 5)
        log.check(at: 5.5, hidden: true)
        // Also the frames while it is open, and the one that shows it closing.
        see(&log, hashes(changing: [(319, 199)]), at: 6)
        log.check(at: 8, hidden: true)
        see(&log, hashes(changing: [(0, 0)]), at: 8.5)
        see(&log, hashes(), at: 10)
        XCTAssertEqual(log.changes.map { $0.tiles.count }, [0], "only the editor's own transition")
        see(&log, hashes(changing: [(0, 0)]), at: 12)
        XCTAssertEqual(log.changes.last?.tiles, [0], "and watching goes on")
    }

    func testNothingIsNotedWhileAPrivateWindowIsInFront() {
        var log = ScreenChangeLog()
        log.setFront(nil, at: 0)
        see(&log, hashes(), at: 1)
        see(&log, hashes(changing: [(0, 0)]), at: 3)
        XCTAssertEqual(log.changes, [])
        log.setFront((app: "Editor", title: "b"), at: 4)
        see(&log, hashes(), at: 5)
        XCTAssertEqual(log.changes.map { $0.tiles.count }, [0], "the first frame after it is a new baseline")
    }
}

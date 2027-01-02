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
        log.add(hashes(), at: 0)
        log.add(hashes(), at: 5)
        XCTAssertEqual(log.changes.map { $0.tiles.count }, [0], "only the window transition so far")
        log.add(hashes(changing: [(0, 0)]), at: 10)
        log.add(hashes(changing: [(319, 199)]), at: 10.5)
        XCTAssertEqual(log.changes.count, 2)
        XCTAssertEqual(log.changes.last?.tiles, [0, 159])
        XCTAssertEqual(log.changes.last?.box.width, 100)
        for step in 0..<200 {
            log.add(hashes(changing: step.isMultiple(of: 2) ? [(0, 0)] : []), at: 20 + Double(step) * 2)
        }
        XCTAssertEqual(log.changes.count, ScreenChangeLog.capacity)
        XCTAssertEqual(log.since(3, now: 418).count, 2)
        log.add(hashes(changing: [(0, 0)]), at: 2000)
        XCTAssertEqual(log.changes.count, 1, "older than ten minutes")
    }

    func testAnIdleWatchForgetsWhatIsTooOld() {
        var log = ScreenChangeLog()
        log.setFront((app: "Editor", title: "secret.txt"), at: 0)
        log.expire(now: ScreenChangeLog.keptFor)
        XCTAssertEqual(log.changes.count, 1)
        log.expire(now: ScreenChangeLog.keptFor + 1)
        XCTAssertEqual(log.changes, [], "no new change was needed")
    }

    func testNothingIsNotedWhileAPrivateWindowIsInFront() {
        var log = ScreenChangeLog()
        log.setFront(nil, at: 0)
        log.add(hashes(), at: 1)
        log.add(hashes(changing: [(0, 0)]), at: 3)
        XCTAssertEqual(log.changes, [])
        log.setFront((app: "Editor", title: "b"), at: 4)
        log.add(hashes(), at: 5)
        XCTAssertEqual(log.changes.map { $0.tiles.count }, [0], "the first frame after it is a new baseline")
    }
}

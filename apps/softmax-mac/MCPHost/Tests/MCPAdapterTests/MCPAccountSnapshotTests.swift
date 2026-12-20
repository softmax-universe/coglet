import Foundation
import XCTest
@testable import MCPHostCore

final class MCPAccountSnapshotTests: XCTestCase {
    func testBackendSnapshotUsesScrubbedAccountObservation() throws {
        let scrubber = SecretScrubber()
        scrubber.register(["NODE_SECRET"])
        let server = MCPAdapterWireTests.Server()
        server.accountList.value = [MCPAccount(id: "acceptance", label: "NODE_SECRET Bearer extra-token")]
        let policy = try MCPPolicy(pins: [], scrubber: scrubber)
        let backend = try MCPAdapterBackend(policy: policy, servers: [server]) { _, _, _ in false }
        let value = try backend.accountSnapshot()
        XCTAssertEqual(value.servers.first?.status, .connected)
        let frame = try value.frame()
        let text = String(decoding: frame, as: UTF8.self)
        XCTAssertFalse(text.contains("NODE_SECRET"))
        XCTAssertFalse(text.contains("extra-token"))
        XCTAssertTrue(text.contains("REDACTED"))
    }
    private func snapshot(status: String = "connected", label: String = "Coglet Acceptance") throws -> MCPAccountSnapshot {
        let data = try JSONSerialization.data(withJSONObject: ["servers": [["server": "googlecalendar", "kind": "composio", "status": status, "accounts": [["id": "acceptance", "label": label]]]]])
        return try JSONDecoder().decode(MCPAccountSnapshot.self, from: data)
    }
    func testEveryFragmentBoundaryAndCoalescedFrames() throws {
        let value = try snapshot(), frame = try value.frame()
        for split in 0...frame.count {
            var decoder = MCPAccountSnapshotDecoder()
            let first = try decoder.append(Array(frame.prefix(split)))
            let second = try decoder.append(Array(frame.dropFirst(split)))
            XCTAssertEqual(first + second, [value])
        }
        var decoder = MCPAccountSnapshotDecoder()
        XCTAssertEqual(try decoder.append(frame + frame), [value, value])
    }
    func testOneByteReads() throws {
        let value = try snapshot()
        var decoder = MCPAccountSnapshotDecoder(), values: [MCPAccountSnapshot] = []
        for byte in try value.frame() { values += try decoder.append([byte]) }
        XCTAssertEqual(values, [value])
    }
    func testOversizeZeroInvalidJSONAndUnknownStatusFailClosed() throws {
        let badFrames: [[UInt8]] = [[0, 0, 0, 0], [0, 0, 128, 1], [0, 0, 0, 1, 255]]
        for bytes in badFrames {
            var decoder = MCPAccountSnapshotDecoder()
            XCTAssertThrowsError(try decoder.append(bytes))
        }
        XCTAssertThrowsError(try snapshot(status: "ready"))
        var decoder = MCPAccountSnapshotDecoder()
        XCTAssertThrowsError(try decoder.append(Array(repeating: 0, count: 4097)))
    }
    func testBoundedLabelsAndDuplicateAccountsRefused() throws {
        XCTAssertThrowsError(try snapshot(label: String(repeating: "x", count: 257)).frame())
        let duplicate = Data(#"{"servers":[{"server":"g","kind":"composio","status":"connected","accounts":[{"id":"a","label":"A"},{"id":"a","label":"B"}]}]}"#.utf8)
        XCTAssertThrowsError(try JSONDecoder().decode(MCPAccountSnapshot.self, from: duplicate).frame())
    }
    func testUnconfiguredUnreachableAndEmptyAreObservationsNotConnection() throws {
        for status in ["unconfigured", "unreachable"] {
            let value = try snapshot(status: status)
            var decoder = MCPAccountSnapshotDecoder()
            XCTAssertEqual(try decoder.append(value.frame()).first?.servers.first?.status.rawValue, status)
        }
        let empty = try JSONDecoder().decode(MCPAccountSnapshot.self, from: Data(#"{"servers":[]}"#.utf8))
        var decoder = MCPAccountSnapshotDecoder()
        XCTAssertEqual(try decoder.append(empty.frame()), [empty])
    }
}

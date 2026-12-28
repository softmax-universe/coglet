import XCTest
@testable import SoftmaxCore

/// An output device: a setting that is nil is one it does not offer.
@MainActor final class FakeVolume: VolumeControlling {
    var level: Int? = 40
    var muted: Bool? = false
    private(set) var changes: [VolumeChange] = []
    private(set) var limits: [Duration] = []

    func run(_ change: VolumeChange, within limit: Duration) async -> VolumeOutcome {
        changes.append(change); limits.append(limit)
        // As the script does: all that was asked for, or nothing.
        if (change.level == nil || level != nil) && (change.muted == nil || muted != nil) {
            level = change.level ?? level
            muted = change.muted ?? muted
        }
        return .settings(VolumeSettings(level: level, muted: muted))
    }
}

@MainActor final class SystemVolumeTests: XCTestCase {
    func testNoArgumentsOnlyReads() async throws {
        let output = FakeVolume(), core = SystemVolumeCore(controller: output)
        let result = try await core.volume([:])
        XCTAssertEqual(result["level"] as? Int, 40)
        XCTAssertEqual(result["muted"] as? Bool, false)
        XCTAssertNil(result["error"])
        XCTAssertEqual(output.changes, [VolumeChange()])
        XCTAssertEqual(output.limits, [SystemVolumeCore.wait])
    }

    func testSettingAndMutingReturnTheStateAfterwards() async throws {
        let output = FakeVolume(), core = SystemVolumeCore(controller: output)
        var result = try await core.volume(["level": 0])
        XCTAssertEqual(result["level"] as? Int, 0)
        XCTAssertEqual(result["muted"] as? Bool, false)
        result = try await core.volume(["muted": true])
        XCTAssertEqual(result["level"] as? Int, 0)
        XCTAssertEqual(result["muted"] as? Bool, true)
        result = try await core.volume(["level": 100, "muted": false])
        XCTAssertEqual(result["level"] as? Int, 100)
        XCTAssertEqual(result["muted"] as? Bool, false)
        XCTAssertNil(result["error"])
        XCTAssertEqual(output.changes, [VolumeChange(level: 0), VolumeChange(muted: true), VolumeChange(level: 100, muted: false)])
    }

    func testBadArgumentsReachNothing() async throws {
        let output = FakeVolume(), core = SystemVolumeCore(controller: output)
        let bad: [[String: Any]] = [
            ["level": -1], ["level": 101], ["level": 50.5], ["level": "50"], ["level": true],
            ["muted": 1], ["muted": 0], ["muted": "true"], ["volume": 50], ["level": 5, "device": "x"]
        ]
        for args in bad {
            do {
                _ = try await core.volume(args)
                XCTFail("\(args)")
            } catch {
                XCTAssertEqual(error as? AgentToolArguments.Failure, .invalid, "\(args)")
            }
        }
        XCTAssertTrue(output.changes.isEmpty)
    }

    /// The planner's arguments arrive as parsed JSON.
    func testParsedJSONKeepsNumbersAndBooleansApart() throws {
        func parse(_ text: String) throws -> [String: Any] {
            try XCTUnwrap(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
        }
        XCTAssertEqual(try SystemVolumeCore.request(try parse(#"{"level":1,"muted":true}"#)), VolumeChange(level: 1, muted: true))
        XCTAssertThrowsError(try SystemVolumeCore.request(try parse(#"{"muted":1}"#)))
        XCTAssertThrowsError(try SystemVolumeCore.request(try parse(#"{"level":false}"#)))
    }

    func testAnOutputWithoutSoftwareVolumeIsAnErrorAndStaysAsItWas() async throws {
        let output = FakeVolume(), core = SystemVolumeCore(controller: output)
        output.level = nil; output.muted = nil
        let asks: [[String: Any]] = [[:], ["level": 20], ["muted": true]]
        for args in asks {
            let result = try await core.volume(args)
            XCTAssertEqual(result["error"] as? String, "NoVolumeControl", "\(args)")
            XCTAssertNil(result["level"])
        }
        // Mute alone can exist. Asking for both must not half succeed.
        output.muted = false
        let both = try await core.volume(["level": 20, "muted": true])
        XCTAssertEqual(both["error"] as? String, "NoVolumeControl")
        XCTAssertEqual(output.muted, false)
        let muted = try await core.volume(["muted": true])
        XCTAssertNil(muted["error"])
        XCTAssertEqual(muted["muted"] as? Bool, true)
    }

    func testAChangeThatDidNotHappenIsNotReportedAsDone() {
        let stuck = SystemVolumeCore.answer(.settings(VolumeSettings(level: 30, muted: false)), to: VolumeChange(muted: true))
        XCTAssertEqual(stuck["error"] as? String, "NotChanged")
        XCTAssertEqual(stuck["muted"] as? Bool, false)
        XCTAssertEqual(SystemVolumeCore.answer(.noAnswer, to: VolumeChange(level: 5))["error"] as? String, "NoAnswer")
        XCTAssertEqual(SystemVolumeCore.answer(.failed, to: VolumeChange())["error"] as? String, "Unavailable")
    }

    func testUnsupportedControlHasADistinctError() {
        XCTAssertEqual(SystemVolumeCore.answer(.noVolumeControl, to: VolumeChange(level: 20, muted: true))["error"] as? String, "NoVolumeControl")
    }
}

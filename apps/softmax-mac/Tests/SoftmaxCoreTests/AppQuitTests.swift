import XCTest
@testable import SoftmaxCore

@MainActor final class FakeQuitter: AppQuitting {
    var apps: [QuitApp] = []
    var accepted = true
    var exits = true
    var running = true
    var calls: [Int32] = []
    func runningApps() -> [QuitApp] { apps }
    func terminate(_ app: QuitApp) -> Bool { calls.append(app.pid); return accepted }
    func isRunning(_ app: QuitApp) -> Bool { running }
    func waitForExit(_ app: QuitApp) async { if exits { running = false } }
}

@MainActor final class AppQuitTests: XCTestCase {
    private func app(_ name: String, _ id: String, pid: Int32 = 42,
                     regular: Bool = true, protected: Bool = false) -> QuitApp {
        QuitApp(app: InstalledApp(name: name, bundleID: id, path: "/Applications/\(name).app"),
                pid: pid, regular: regular, protected: protected)
    }
    private func answer(_ fake: FakeQuitter, _ name: String) async throws -> [String: Any] {
        try await AppQuitCore(controller: fake).quit(["name": name])
    }
    func testResolvesExactAliasAndFuzzyRunningNames() async throws {
        for name in ["CraftMax", "craft macs", "cra"] {
            let fake = FakeQuitter()
            fake.apps = [app("CraftMax", "com.softmax.craftmax")]
            let result = try await answer(fake, name)
            XCTAssertEqual(result["quit"] as? String, "CraftMax")
            XCTAssertEqual(fake.calls, [42])
        }
    }
    func testNotRunningAndSystemProcessesHaveNoEffect() async throws {
        let fake = FakeQuitter()
        fake.apps = [app("Helper", "helper", regular: false)]
        for name in ["Safari", "Helper"] {
            let result = try await answer(fake, name)
            XCTAssertEqual(result["error"] as? String, "NotRunning")
        }
        XCTAssertTrue(fake.calls.isEmpty)
    }
    func testRefusesSelfAndFinder() async throws {
        for target in [app("Softmax", "self", protected: true), app("Softmax", "com.softmax.app"),
                       app("Softmax Proof", "com.softmax.app.proof"), app("Finder", "com.apple.finder")] {
            let fake = FakeQuitter(); fake.apps = [target]
            let result = try await answer(fake, target.app.name)
            XCTAssertEqual(result["error"] as? String, "Denied")
            XCTAssertTrue(fake.calls.isEmpty)
        }
    }
    func testAmbiguousNamesAndMultipleProcessesDoNotQuitAnything() async throws {
        for apps in [[app("Editor", "one"), app("Editor", "two", pid: 43)],
                     [app("Editor", "one"), app("Editor", "one", pid: 43)]] {
            let fake = FakeQuitter(); fake.apps = apps
            let result = try await answer(fake, "Editor")
            XCTAssertEqual(result["error"] as? String, "Ambiguous")
            XCTAssertTrue(fake.calls.isEmpty)
        }
    }
    func testRefusalStillRunningAndExitRaceAreDistinct() async throws {
        let fake = FakeQuitter(); fake.apps = [app("Editor", "one")]
        fake.accepted = false
        var result = try await answer(fake, "Editor")
        XCTAssertEqual(result["error"] as? String, "Refused")
        fake.accepted = true; fake.exits = false
        result = try await answer(fake, "Editor")
        XCTAssertEqual(result["error"] as? String, "StillRunning")
        fake.running = false
        result = try await answer(fake, "Editor")
        XCTAssertEqual(result["error"] as? String, "NotRunning")
        XCTAssertEqual(fake.calls.count, 2)
    }
    func testArgumentsAreClosedAndNamesAreNotPaths() async throws {
        let fake = FakeQuitter(), core = AppQuitCore(controller: FakeQuitter())
        let invalid: [[String: Any]] = [["name": "Editor", "force": true], [:], ["name": 1]]
        for args in invalid {
            do { _ = try await core.quit(args); XCTFail("invalid arguments accepted") } catch {}
        }
        let result = try await answer(fake, "/Applications/Editor.app")
        XCTAssertEqual(result["error"] as? String, "NotRunning")
        XCTAssertTrue(fake.calls.isEmpty)
    }
}

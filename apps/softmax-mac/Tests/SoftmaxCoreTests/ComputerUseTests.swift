import XCTest
@testable import SoftmaxCore

@MainActor final class ComputerUseTests: XCTestCase {
    private final class Shooter: ScreenShooting {
        private(set) var requests: [ScreenShotRequest] = []
        func shoot(_ request: ScreenShotRequest) async -> [String: Any] {
            requests.append(request)
            return ["data": "AA=="]
        }
    }

    func testEverySwitchIsNewAndOffAndUnbuiltOnesStayLocked() throws {
        let suite = "ComputerUseTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let registry = PluginRegistry(defaults: defaults)
        for capability in ComputerUseCapability.allCases { registry.register(capability.descriptor) }
        for capability in ComputerUseCapability.allCases {
            XCTAssertFalse(registry.isEnabled(capability.pluginID), capability.rawValue)
            XCTAssertTrue(capability.pluginID.hasPrefix("computer."))
        }
        XCTAssertEqual(ComputerUseCapability.allCases.filter(\.isAvailable), [.screen, .shell, .files, .automation])
        XCTAssertTrue(ComputerUseCapability.isSwitch("computer.shell"))
        XCTAssertFalse(ComputerUseCapability.isSwitch(ClipboardCore.pluginID))
    }

    func testNewSwitchesStartOffWhateverTheAppleScriptPluginHasStored() throws {
        let suite = "ComputerUseTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let registry = PluginRegistry(defaults: defaults)
        registry.register(AppleScriptTools.descriptor)
        for capability in ComputerUseCapability.allCases { registry.register(capability.descriptor) }
        registry.setEnabled(true, id: AppleScriptTools.pluginID)
        XCTAssertFalse(registry.isEnabled(ComputerUseCapability.automation.pluginID))
    }

    func testArgumentsAreClosed() throws {
        XCTAssertEqual(try ScreenShotRequest(arguments: [:]).scope, .activeDisplay)
        XCTAssertEqual(try ScreenShotRequest(arguments: [:]).maxEdge, 1536)
        XCTAssertEqual(try ScreenShotRequest(arguments: ["scope": "window", "window_id": 7]).scope, .window(7))
        let edge = try ScreenShotRequest(arguments: ["scope": "active_window", "max_edge_px": 512])
        XCTAssertEqual([edge.maxEdge, edge.scope == .activeWindow ? 1 : 0], [512, 1])
        let refused: [[String: Any]] = [["scope": "window"], ["window_id": 7], ["scope": "all"], ["scope": 1],
            ["max_edge_px": 511], ["max_edge_px": 2561], ["max_edge_px": 600.5], ["max_edge_px": true],
            ["scope": "window", "window_id": 0], ["path": "/tmp/x"]]
        for arguments in refused {
            XCTAssertThrowsError(try ScreenShotRequest(arguments: arguments), "\(arguments)")
        }
    }

    func testScreenCaptureIsOfferedAndRunsOnlyWhileItsSwitchIsOn() async throws {
        let shooter = Shooter()
        let set = ScreenCaptureCore.toolSet(shooter: shooter)
        XCTAssertEqual(set.pluginID, ComputerUseCapability.screen.pluginID)
        XCTAssertEqual(set.tools.map(\.name), ["screen.capture"])
        XCTAssertTrue(AgentToolName.handles("screen.capture"))
        _ = try await set.tools[0].perform(["scope": "cursor_display"])
        XCTAssertEqual(shooter.requests.map(\.scope), [.cursorDisplay])
        do {
            _ = try await set.tools[0].perform(["scope": "nowhere"])
            XCTFail("expected a refusal")
        } catch { XCTAssertEqual(shooter.requests.count, 1) }
    }
}

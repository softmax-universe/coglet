import XCTest
@testable import SoftmaxCore

@MainActor final class FakeMacHooks: MacHooking {
    var calls: [MacHookCall] = []
    func perform(_ call: MacHookCall) async -> [String: Any] {
        calls.append(call)
        return ["done": true]
    }
}

@MainActor final class MacHookToolsTests: XCTestCase {
    func testEachToolBelongsToOneSwitchAndReachesTheSystemWithCheckedArguments() async throws {
        let hooks = FakeMacHooks()
        let sets = MacHookTools.toolSets(hooks)
        XCTAssertEqual(sets.flatMap { $0.tools.map(\.name) }, MacHookTools.toolNames)
        XCTAssertEqual(sets.map(\.pluginID),
                       ["computer.monitor", "computer.control", "computer.automation", "computer.clipboard"])
        let window = sets[1].tools[1]
        _ = try await window.perform(["id": "12:0", "title": "Notes", "action": "move", "x": -1920, "y": 40])
        XCTAssertEqual(hooks.calls, [.windowControl(id: "12:0", title: "Notes",
                                                     action: .move(x: -1920, y: 40, width: nil, height: nil))])
    }

    func testArgumentsAreClosed() throws {
        XCTAssertEqual(try MacHookTools.parse("screen.watch_start", [:]), .watchStart(framesPerSecond: 2))
        XCTAssertEqual(try MacHookTools.parse("screen.diff", [:]), .screenDiff(seconds: 60))
        XCTAssertEqual(try MacHookTools.parse("macos.shortcuts", ["action": "run", "name": "Focus"]),
                       .shortcutRun(name: "Focus", input: nil))
        XCTAssertEqual(try MacHookTools.parse("macos.menus", ["path": ["File", "New"], "press": true]),
                       .menus(path: ["File", "New"], press: true, statusItems: false))
        let refused: [(String, [String: Any])] = [
            ("screen.watch_start", ["frames_per_second": 30]), ("screen.diff", ["seconds": true]),
            ("clipboard.read", ["all": true]), ("macos.menus", ["press": true]),
            ("macos.menus", ["path": ["a", "b", "c", "d", "e"]]), ("macos.shortcuts", ["action": "run"]),
            ("macos.shortcuts", ["action": "run", "name": "-x"]), ("macos.shortcuts", ["action": "list", "name": "x"]),
            ("macos.spotlight", ["query": "-live"]), ("macos.notify", ["body": "x"]),
            ("window.control", ["id": "1:0", "title": "a", "action": "quit"]),
            ("window.control", ["id": "1:0", "title": "a", "action": "close", "x": 1]),
            ("window.control", ["id": "1:0", "title": "a", "action": "move", "x": 1, "y": 1, "width": 200]),
            ("window.control", ["id": "1:0", "action": "close"]), ("unknown", [:])
        ]
        for (name, arguments) in refused {
            XCTAssertThrowsError(try MacHookTools.parse(name, arguments), "\(name) \(arguments)")
        }
    }
}

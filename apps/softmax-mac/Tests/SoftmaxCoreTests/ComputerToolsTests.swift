import XCTest
@testable import SoftmaxCore

@MainActor final class ComputerToolsTests: XCTestCase {
    private final class Executor: ComputerExecuting {
        private(set) var calls: [ComputerCall] = []
        func execute(_ call: ComputerCall) async -> ComputerReply {
            calls.append(call)
            return ComputerReply(["done": true])
        }
    }

    func testEachSetBelongsToItsOwnSwitchAndAllNamesAreAdmitted() {
        let executor = Executor()
        let sets = [ComputerTools.shell(executor), ComputerTools.files(executor), ComputerTools.script(executor)]
        XCTAssertEqual(sets.map(\.pluginID), ["computer.shell", "computer.files", "computer.automation"])
        XCTAssertEqual(sets.flatMap { $0.tools.map(\.name) }, ComputerTools.names)
        XCTAssertTrue(ComputerTools.names.allSatisfy(AgentToolName.handles))
        XCTAssertFalse(AppleScriptTools.toolNames.contains(ComputerTools.scriptName), "the old switch must not allow it")
    }

    func testArgumentsAreClosedAndBounded() async throws {
        let executor = Executor()
        let exec = ComputerTools.shell(executor).tools[0]
        let refused: [[String: Any]] = [[:], ["command": "a", "argv": ["b"]], ["command": ""], ["argv": [""]],
            ["command": "a\0b"], ["command": "a", "timeout_ms": 120_001], ["command": "a", "env": ["A=B": "c"]],
            ["command": "a", "sudo": true], ["command": 1]]
        for arguments in refused {
            let answer = try await exec.perform(arguments)
            XCTAssertEqual(answer["error"] as? String, "InvalidArguments", "\(arguments)")
        }
        XCTAssertTrue(executor.calls.isEmpty)
        XCTAssertEqual(try ComputerTools.parse("shell.exec", ["command": "ls"]), .exec(ShellCommand(
            command: "ls", argv: [], directory: nil, environment: [:], timeoutMilliseconds: 30_000)))
        XCTAssertEqual(try ComputerTools.parse("fs.move", ["path": "~/a", "action": "trash"]), .trash(path: "~/a"))
        XCTAssertThrowsError(try ComputerTools.parse("fs.move", ["path": "~/a"]))
        XCTAssertThrowsError(try ComputerTools.parse("fs.edit", ["path": "a", "edits": [["old": "", "new": "b"]]]))
        XCTAssertThrowsError(try ComputerTools.parse("applescript.run", ["script": "x", "language": "shell"]))
    }

    func testTextIsCutByItsEncodedSizeOnWholeCharacters() {
        XCTAssertEqual(ToolText.fit("aé\n", 100).text, "aé\n")
        XCTAssertEqual(ToolText.fit("aé\n", 3).text, "aé")
        XCTAssertEqual(ToolText.fit("aé\n", 2).text, "a")
        XCTAssertEqual(ToolText.fit("abc\n", 7, keepEnd: true).text, "c\n")
        XCTAssertEqual(ToolText.fit("\u{1}\u{1}", 6).cut, true)
    }
}

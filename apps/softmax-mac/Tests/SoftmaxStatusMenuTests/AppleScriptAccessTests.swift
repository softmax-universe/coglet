import Foundation
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor final class AppleScriptAccessTests: XCTestCase {
    func testRefusalTargetsAndArgumentsAndTimeout() async {
        var result = MacOSScriptResult(status: 1, output: "Not authorized (-1743)", truncated: false)
        let scripts = AppleScriptPlugin(execute: { command, timeout in
            XCTAssertEqual(command.executable, "/usr/bin/osascript")
            XCTAssertEqual(command.arguments, ["", "a query"])
            XCTAssertEqual(command.input, Data(AppleScriptOperation.searchNotes.source.utf8))
            XCTAssertEqual(command.inputIndex, 0)
            XCTAssertEqual(timeout, .seconds(12))
            return result
        })
        let refused = await scripts.run(.searchNotes, arguments: ["a query"])
        XCTAssertEqual(refused, .notAllowed)
        XCTAssertEqual(scripts.refused, ["Notes"])
        result = MacOSScriptResult(status: 1, output: "some other error", truncated: false)
        _ = await scripts.run(.searchNotes, arguments: ["a query"])
        XCTAssertEqual(scripts.refused, ["Notes"])
        result = MacOSScriptResult(status: 0, output: "a note", truncated: false)
        _ = await scripts.run(.searchNotes, arguments: ["a query"])
        XCTAssertTrue(scripts.refused.isEmpty)
    }

    /// Compile without running Apple events or prompting for consent.
    func testAllReviewedScriptsCompileOnMacOS() throws {
        for operation in AppleScriptOperation.allCases {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/osacompile")
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
            defer { try? FileManager.default.removeItem(at: directory) }
            let input = directory.appendingPathComponent("input.applescript")
            try operation.source.write(to: input, atomically: true, encoding: .utf8)
            process.arguments = ["-o", directory.appendingPathComponent("compiled.scpt").path, input.path]
            try process.run()
            process.waitUntilExit()
            XCTAssertEqual(process.terminationStatus, 0, operation.rawValue)
        }
    }
}

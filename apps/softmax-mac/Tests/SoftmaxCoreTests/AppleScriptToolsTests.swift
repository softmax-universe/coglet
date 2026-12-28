import XCTest
@testable import SoftmaxCore

@MainActor final class FakeAppleScripts: AppleScriptControlling {
    var calls = 0
    func run(_ operation: AppleScriptOperation, arguments: [String]) async -> AppleScriptAnswer {
        calls += 1
        return .text("a note")
    }
}

final class AppleScriptToolsTests: XCTestCase {
    func testArgumentLimitsAndNoScriptInterpolation() throws {
        XCTAssertEqual(try AppleScriptTools.arguments(.searchNotes, ["query": String(repeating: "x", count: 256)]).first?.count, 256)
        let invalid: [[String: Any]] = [["query": String(repeating: "x", count: 257)], ["query": String(repeating: "é", count: 129)],
                                        ["query": ""], ["query": "a\0b"], ["query": 1], ["query": "x", "script": "x"]]
        for args in invalid {
            XCTAssertThrowsError(try AppleScriptTools.arguments(.searchNotes, args))
        }
        XCTAssertThrowsError(try AppleScriptTools.arguments(.createNote, ["title": "x", "body": String(repeating: "x", count: 8193)]))
        XCTAssertThrowsError(try AppleScriptTools.arguments(.createNote, ["title": String(repeating: "x", count: 257), "body": "x"]))
        XCTAssertThrowsError(try AppleScriptTools.arguments(.finderSelection, ["path": "/"]))
        XCTAssertThrowsError(try AppleScriptTools.arguments(.unreadMail, ["mailbox": "x"]))
        let injection = "\" & do shell script \"anything"
        XCTAssertEqual(try AppleScriptTools.arguments(.searchNotes, ["query": injection]), [injection])
        XCTAssertFalse(AppleScriptOperation.searchNotes.source.contains(injection))
        let encoded = try AppleScriptTools.arguments(.createNote, ["title": "Title", "body": "<img src='https://example.com'>\n&"])
        XCTAssertEqual(encoded, ["Title", "<div>&lt;img src=&#39;https://example.com&#39;&gt;<br>&amp;</div>"])
    }

    func testRefusalAndResultParsingFailsClosed() {
        for operation in AppleScriptOperation.allCases {
            XCTAssertEqual(AppleScriptTools.answer(operation, status: 1, output: "Not authorized (-1743)", truncated: false), .notAllowed)
            XCTAssertEqual(AppleScriptTools.answer(operation, status: 1, output: "other failure", truncated: false), .failed)
            XCTAssertEqual(AppleScriptTools.answer(operation, status: 0, output: "created", truncated: true), .failed)
            XCTAssertEqual(AppleScriptTools.answer(operation, status: 0, output: String(repeating: "x", count: 60_001), truncated: false), .failed)
        }
        XCTAssertEqual(AppleScriptTools.answer(.unreadMail, status: 0, output: "12\n", truncated: false), .count(12))
        XCTAssertEqual(AppleScriptTools.answer(.unreadMail, status: 0, output: "-1", truncated: false), .failed)
        XCTAssertEqual(AppleScriptTools.answer(.createNote, status: 0, output: "created\n", truncated: false), .created)
        XCTAssertEqual(AppleScriptTools.answer(.searchNotes, status: 0, output: "(-1743)", truncated: false), .text("(-1743)"))
    }
}

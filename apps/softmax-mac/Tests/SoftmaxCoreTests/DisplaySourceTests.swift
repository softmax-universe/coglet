import XCTest
@testable import SoftmaxCore

@MainActor final class DisplaySourceTests: XCTestCase {
    private final class Window: DisplaySurfaceWindow {
        var review: (@MainActor (Int, Bool) -> Void)?
        var closed = false
        var log: DisplayLog?
        func close() { closed = true; review = nil; log = nil }
        func updateLog(_ log: DisplayLog) -> Bool { self.log = log; return !closed }
        func configureDiffReview(_ handler: @escaping @MainActor (Int, Bool) -> Void) { review = handler }
    }
    private final class Host: DisplaySurfaceHost {
        var windows: [Window] = []
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            let window = Window(); windows.append(window); return window
        }
    }
    private let patch = "--- a/a.swift\n+++ b/a.swift\n@@ -1 +1 @@\n-old\n+new"
    private func call(_ tools: DisplayTools, _ name: String, _ args: [String: Any]) async throws -> [String: Any] {
        try await XCTUnwrap(tools.toolSet.tools.first { $0.name == name }).perform(args)
    }

    func testCodeValidationAndJumpBounds() throws {
        for language in DisplaySourcePolicy.languages {
            XCTAssertNoThrow(try DisplayCode(text: "let a = 1\n", language: language, line: 2).validate())
        }
        for code in [DisplayCode(text: "x", line: 0), DisplayCode(text: "x", line: 2),
                     DisplayCode(text: "x", language: "html"), DisplayCode(text: ""),
                     DisplayCode(text: "\u{1b}[31m"), DisplayCode(text: String(repeating: "é", count: 4097))] {
            XCTAssertThrowsError(try code.validate())
        }
        XCTAssertNoThrow(try DisplayCode(text: String(repeating: "é", count: 4096)).validate())
    }

    func testDiffColumnsAndAdmission() throws {
        let diff = DisplayDiff(text: patch, sideBySide: true, review: true)
        try diff.validate()
        XCTAssertEqual(diff.hunks, ["@@ -1 +1 @@"])
        XCTAssertTrue(diff.columns.0.contains("--- a/a.swift"))
        XCTAssertTrue(diff.columns.1.contains("+++ b/a.swift"))
        XCTAssertFalse(diff.columns.0.contains("+new")); XCTAssertFalse(diff.columns.1.contains("-old"))
        XCTAssertEqual(diff.columns.0.components(separatedBy: "\n").count, diff.columns.1.components(separatedBy: "\n").count)
        XCTAssertThrowsError(try DisplayDiff(text: "no hunks").validate())
        XCTAssertThrowsError(try DisplayDiff(text: String(repeating: "@@ -1 +1 @@\n", count: 101)).validate())
    }

    func testDiffHeaderPrefixesInsideHunksStayInTheirOwnColumn() throws {
        let lines = ["--- a/first", "+++ b/first", "@@ -1,3 +1,3 @@",
                     "---counter", "--- file-like content", "+++counter", "+++ file-like content", " context",
                     "@@ -8 +8 @@", "----", "++++", "\\ No newline at end of file",
                     "--- a/second", "+++ b/second", "@@ -0,0 +1 @@", "+++new file",
                     "--- a/third", "+++ b/third", "@@ -1 +0,0 @@", "---deleted file"]
        let diff = DisplayDiff(text: lines.joined(separator: "\n"), sideBySide: true)
        try diff.validate()
        let (left, right) = diff.columns
        var expectedLeft = lines, expectedRight = lines
        for index in [5, 6, 10, 15] { expectedLeft[index] = "" }
        for index in [3, 4, 9, 19] { expectedRight[index] = "" }
        XCTAssertEqual(left.components(separatedBy: "\n"), expectedLeft)
        XCTAssertEqual(right.components(separatedBy: "\n"), expectedRight)
    }

    func testDiffWithoutFileHeadersAndNoNewlineMarkerPreservesHunkCounts() {
        let lines = ["@@ -1 +1 @@", "---old", "\\ No newline at end of file", "+++new",
                     "\\ No newline at end of file", "--- a/next", "+++ b/next", "@@ -1 +1 @@", "-x", "+y"]
        let (left, right) = DisplayDiff(text: lines.joined(separator: "\n")).columns
        var expectedLeft = lines, expectedRight = lines
        for index in [3, 9] { expectedLeft[index] = "" }
        for index in [1, 8] { expectedRight[index] = "" }
        XCTAssertEqual(left.components(separatedBy: "\n"), expectedLeft)
        XCTAssertEqual(right.components(separatedBy: "\n"), expectedRight)
    }

    func testANSIStreamingSplitsAndControlSuppression() throws {
        var log = DisplayLog()
        try log.append("plain\u{1b}["); try log.append("31mred\u{1b}[0m normal")
        XCTAssertEqual(log.text, "plainred normal")
        XCTAssertEqual(log.runs.map(\.color), [nil, 1, nil])
        try log.append("\u{1b}]52;c;secret"); try log.append("\u{1b}"); try log.append("\\safe\u{1b}[2J\u{7}\u{0}!")
        XCTAssertEqual(log.text, "plainred normalsafe!")
        XCTAssertFalse(log.text.contains("secret"))
        try log.append("\u{1b}]8;;https://example.com\u{7}label\u{1b}]8;;\u{1b}\\")
        XCTAssertTrue(log.text.hasSuffix("label"))
    }

    func testExtendedColoursControlStringsAndCRLF() throws {
        var log = DisplayLog()
        try log.append("\u{1b}[38;5;31ma\u{1b}[48;2;1;2;31mb\u{1b}(Bc\u{1b}Phidden\u{1b}\\d")
        XCTAssertEqual(log.text, "abcd")
        XCTAssertEqual(log.runs.map(\.color), [nil])
        try log.append("\u{1b}]0;unterminated\r\nvisible")
        XCTAssertEqual(log.text, "abcd\nvisible")
        XCTAssertEqual(DisplayCode(text: "a\r\nb", line: 2).text, "a\nb")
        XCTAssertEqual(DisplayDiff(text: "@@ -1 +1 @@\r\n-a\r\n+b").hunks, ["@@ -1 +1 @@"])
    }

    func testLogEvictsAtUnicodeAndLineBoundsAndRejectsBeforeMutation() throws {
        var log = DisplayLog()
        for _ in 0..<12 { try log.append(String(repeating: "🙂", count: 2048)) }
        XCTAssertEqual(log.text.utf8.count, DisplayLog.maxBytes)
        XCTAssertTrue(log.text.allSatisfy { $0 == "🙂" })
        let before = log
        XCTAssertThrowsError(try log.append(String(repeating: "x", count: 8193)))
        XCTAssertEqual(log, before)
        for _ in 0..<3 { try log.append(String(repeating: "line\n", count: 1000)) }
        XCTAssertLessThanOrEqual(log.text.components(separatedBy: "\n").count, DisplayLog.maxLines)
    }

    func testToolsOwnTheirLogsAndDiffDecisionsAndCloseOnDisable() async throws {
        let host = Host()
        let owned = DisplaySurfaceManager(host: host)
        let tools = DisplayTools(surfaces: owned), other = DisplayTools(surfaces: owned)
        let shown = try await call(tools, "display.append_log", ["text": "one"])
        let raw = try XCTUnwrap(shown["id"] as? String), id = try XCTUnwrap(UUID(uuidString: raw))
        let denied = try await call(other, "display.append_log", ["id": raw, "text": "attack"])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        _ = try await call(tools, "display.append_log", ["id": raw, "text": "two"])
        XCTAssertEqual(host.windows.first?.log?.text, "onetwo")
        if case .log(let log) = owned.list().first?.content { XCTAssertEqual(log.text, "onetwo") }
        else { XCTFail("manager must retain the same visible tail") }
        let manual = try owned.open(.log(DisplayLog()))
        let foreign = try await call(tools, "display.append_log", ["id": manual.uuidString, "text": "no"])
        XCTAssertEqual(foreign["error"] as? String, "Denied")
        let code = try await call(tools, "display.show_code", ["text": "let x = 1", "language": "swift"])
        let wrongKind = try await call(tools, "display.append_log", ["id": code["id"]!, "text": "no"])
        XCTAssertEqual(wrongKind["error"] as? String, "Denied")
        let diff = try await call(tools, "display.show_diff", ["text": patch, "review": true, "layout": "side_by_side"])
        let diffID = try XCTUnwrap(diff["id"] as? String)
        host.windows.last?.review?(100, true)
        host.windows.last?.review?(0, true)
        host.windows.last?.review?(0, false)
        let result = try await call(tools, "display.diff_decisions", ["id": diffID])
        let decisions = try XCTUnwrap(result["decisions"] as? [[String: Any]])
        XCTAssertEqual(decisions.count, 1); XCTAssertEqual(decisions.first?["approved"] as? Bool, true)
        let foreignReview = try await call(other, "display.diff_decisions", ["id": diffID])
        XCTAssertEqual(foreignReview["error"] as? String, "Denied")
        owned.close(id)
        let closed = try await call(tools, "display.append_log", ["id": raw, "text": "no"])
        XCTAssertEqual(closed["error"] as? String, "Denied")
        owned.setEnabled(false)
        XCTAssertTrue(host.windows.allSatisfy { $0.closed }); XCTAssertTrue(owned.list().isEmpty)
        let disabled = try await call(tools, "display.append_log", ["text": "no"])
        XCTAssertEqual(disabled["error"] as? String, "Unavailable")
    }

    func testMalformedToolArgumentsHaveNoSideEffects() async throws {
        let host = Host(), manager = DisplaySurfaceManager(host: host)
        let tools = DisplayTools(surfaces: manager)
        for (name, args) in [
            ("display.show_code", ["text": "x", "line": true]),
            ("display.show_code", ["text": "x", "line": 1.5]),
            ("display.show_code", ["text": "x", "path": "/etc/passwd"]),
            ("display.show_diff", ["text": patch, "review": 1]),
            ("display.show_diff", ["text": patch, "layout": "other"]),
            ("display.append_log", ["text": "x", "command": "pwd"])
        ] as [(String, [String: Any])] {
            do { _ = try await call(tools, name, args); XCTFail("must refuse \(args)") } catch {}
        }
        XCTAssertTrue(host.windows.isEmpty)
    }
}

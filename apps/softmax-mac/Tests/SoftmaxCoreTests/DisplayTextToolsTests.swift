import XCTest
@testable import SoftmaxCore

@MainActor final class DisplayTextToolsTests: XCTestCase {
    private final class Window: DisplaySurfaceWindow {
        var closed = false
        func close() { closed = true }
    }
    private final class Host: DisplaySurfaceHost {
        var windows: [Window] = []
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            let window = Window(); windows.append(window); return window
        }
    }
    private func call(_ tools: DisplayTools, _ args: [String: Any],
                      name: String = "display.show") async -> [String: Any] {
        do { return try await tools.toolSet.tools.first { $0.name == name }!.perform(args) }
        catch { return ["error": "Denied"] }
    }

    func testBothKindsOpenListAndCloseWithoutURLOrContentEcho() async throws {
        for (kind, text) in [("text", "A plan\nhttps://example.com\n<b>literal</b>"), ("table", "Name\tValue\nA\t1")] {
            let host = Host()
            let hosted = DisplaySurfaceManager(host: host)
            let tools = DisplayTools(surfaces: hosted)
            let result = await call(tools, ["kind": kind, "text": text])
            let id = try XCTUnwrap(result["id"] as? String)
            XCTAssertEqual(result["kind"] as? String, kind)
            XCTAssertNil(result["url"])
            XCTAssertEqual(hosted.list().first?.title, DisplayTools.titlePrefix + (kind == "text" ? "Text" : "Table"))
            XCTAssertEqual(hosted.list().first?.content, kind == "text" ? DisplayContent.text(text) : DisplayContent.table(text))
            let listed = await call(tools, [:], name: "display.list")
            let rows = try XCTUnwrap(listed["surfaces"] as? [[String: Any]])
            XCTAssertEqual(rows.count, 1)
            XCTAssertEqual(rows[0]["id"] as? String, id)
            XCTAssertNil(rows[0]["url"]); XCTAssertNil(rows[0]["text"])
            let closed = await call(tools, ["id": id], name: "display.close")
            XCTAssertEqual(closed["closed"] as? Int, 1)
            XCTAssertTrue(host.windows[0].closed)
            XCTAssertTrue(hosted.list().isEmpty)
        }
    }

    func testBadInputNeverReplacesExistingWindow() async throws {
        let host = Host()
        let hosted = DisplaySurfaceManager(host: host)
        let hostedTools = DisplayTools(surfaces: hosted)
        let original = await call(hostedTools, ["kind": "text", "text": "Keep me"])
        let id = try XCTUnwrap(original["id"] as? String)
        let tooManyRows = Array(repeating: "x", count: 201).joined(separator: "\n")
        let tooManyColumns = Array(repeating: "x", count: 21).joined(separator: "\t") + "\ny"
        let bad: [[String: Any]] = [
            ["kind": "text"], ["kind": "table", "url": "https://example.com"],
            ["kind": "web", "text": "not a URL"], ["kind": "text", "text": 42],
            ["kind": "text", "text": ""], ["kind": "text", "text": "x", "url": "https://example.com"],
            ["kind": "text", "text": "x", "extra": true],
            ["kind": "text", "text": String(repeating: "é", count: 4097)],
            ["kind": "table", "text": String(repeating: "x", count: 8193)],
            ["kind": "table", "text": "header"], ["kind": "table", "text": "A\tB\nx"],
            ["kind": "table", "text": "\tB\nx\ty"],
            ["kind": "table", "text": tooManyRows],
            ["kind": "table", "text": tooManyColumns],
            ["kind": "web", "url": "javascript:alert(1)"]
        ]
        for var args in bad {
            args["replace_id"] = id
            let result = await call(hostedTools, args)
            XCTAssertEqual(result["error"] as? String, "Denied")
            XCTAssertEqual(hosted.list().map(\.id.uuidString), [id])
            XCTAssertFalse(host.windows[0].closed)
        }
        let replaced = await call(hostedTools, ["kind": "table", "text": "A\nB", "replace_id": id])
        XCTAssertNotNil(replaced["id"])
        XCTAssertTrue(host.windows[0].closed)
        XCTAssertEqual(hosted.list().count, 1)
    }

    func testBoundsCapAndDisable() async throws {
        let host = Host()
        let hosted = DisplaySurfaceManager(host: host)
        let hostedTools = DisplayTools(surfaces: hosted)
        for _ in 0..<9 {
            let result = await call(hostedTools, ["kind": "text", "text": String(repeating: "é", count: 4096)])
            XCTAssertNotNil(result["id"])
        }
        XCTAssertEqual(hosted.list().count, 8)
        XCTAssertTrue(host.windows[0].closed)
        hosted.setEnabled(false)
        XCTAssertTrue(host.windows.allSatisfy({ $0.closed }))
        let refused = await call(hostedTools, ["kind": "table", "text": "A\nB"])
        XCTAssertEqual(refused["error"] as? String, "Unavailable")
        XCTAssertTrue(hosted.list().isEmpty)
    }

    func testTableParsingAndSchema() throws {
        XCTAssertEqual(try DisplayTextPolicy.tableRows("A\tB\r\nx\t\r\n"), [["A", "B"], ["x", ""]])
        XCTAssertEqual(try DisplayTextPolicy.tableRows(Array(repeating: "x", count: 200).joined(separator: "\n")).count, 200)
        let tools = DisplayTools(surfaces: DisplaySurfaceManager(host: Host()))
        let show = try XCTUnwrap(tools.toolSet.tools.first)
        XCTAssertLessThanOrEqual(show.description.utf8.count, 512)
        let parameters = try XCTUnwrap(show.entry["parameters"] as? [String: Any])
        XCTAssertEqual(parameters["additionalProperties"] as? Bool, false)
        // Model APIs refuse these at the top level of a tool schema, and the hub passes it on unchanged.
        for key in ["oneOf", "anyOf", "allOf"] { XCTAssertNil(parameters[key], key) }
        XCTAssertEqual(show.required, ["kind"])
    }
}

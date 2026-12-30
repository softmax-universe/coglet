import XCTest
@testable import SoftmaxCore

@MainActor final class WorkspaceDisplayTests: XCTestCase {
    private final class Window: DisplaySurfaceWindow {
        var closed = false
        var value: DisplayWidget?
        func close() { closed = true }
        func updateWidget(_ widget: DisplayWidget) -> Bool { value = widget; return true }
    }
    private final class Host: DisplaySurfaceHost {
        var windows: [Window] = []
        var userClosed: ((SurfaceID) -> Void)?
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            userClosed = onClosed
            let window = Window(); windows.append(window); return window
        }
    }
    private func call(_ tools: DisplayTools, _ name: String, _ args: [String: Any]) async -> [String: Any] {
        do { return try await tools.toolSet.tools.first { $0.name == name }!.perform(args) }
        catch { return ["error": "Denied"] }
    }

    func testWidgetUpdatesInPlaceAndOnlyItsOwnerCanUpdate() async throws {
        let host = Host(), manager = DisplaySurfaceManager(host: Host())
        let live = DisplaySurfaceManager(host: host)
        let tools = DisplayTools(surfaces: live)
        let created = await call(tools, "display.pin_widget", ["title": "CI", "progress": 0.1])
        let id = try XCTUnwrap(created["id"] as? String)
        let updated = await call(tools, "display.update_widget", ["id": id, "title": "Done", "progress": 1,
                                                               "metrics": [["key": "Build", "value": "Passed"]]])
        XCTAssertEqual(updated["id"] as? String, id)
        XCTAssertEqual(host.windows.count, 1)
        XCTAssertEqual(host.windows[0].value?.progress, 1)
        XCTAssertEqual(live.list().first?.id.uuidString, id)
        let other = DisplayTools(surfaces: live)
        let refused = await call(other, "display.update_widget", ["id": id, "title": "No"])
        XCTAssertEqual(refused["error"] as? String, "Denied")
        XCTAssertTrue(manager.list().isEmpty)
        host.userClosed?(UUID(uuidString: id)!)
        XCTAssertTrue(live.list().isEmpty)
        let stale = await call(tools, "display.update_widget", ["id": id, "title": "No"])
        XCTAssertEqual(stale["error"] as? String, "Denied")
    }

    func testInvalidWidgetInputsAreAtomic() async throws {
        let host = Host(), tools = DisplayTools(surfaces: DisplaySurfaceManager(host: Host()))
        let live = DisplaySurfaceManager(host: host)
        let owner = DisplayTools(surfaces: live)
        let created = await call(owner, "display.pin_widget", ["title": "Keep"])
        let id = try XCTUnwrap(created["id"] as? String)
        for extra: [String: Any] in [
            ["progress": true], ["progress": -0.1], ["progress": Double.nan], ["progress": 1.1],
            ["deadline": Double.infinity], ["deadline": -1], ["detail": 42], ["unknown": "x"],
            ["metrics": [["key": "k", "value": "v", "url": "bad"]]],
            ["metrics": Array(repeating: ["key": "k", "value": "v"], count: 9)]
        ] {
            var args: [String: Any] = ["id": id, "title": "Changed"]
            args.merge(extra) { _, new in new }
            let result = await call(owner, "display.update_widget", args)
            XCTAssertEqual(result["error"] as? String, "Denied")
            XCTAssertNil(host.windows[0].value)
        }
        let long = await call(tools, "display.pin_widget", ["title": String(repeating: "é", count: 81)])
        XCTAssertEqual(long["error"] as? String, "Denied")
        live.setEnabled(false)
        XCTAssertTrue(host.windows[0].closed)
        let disabled = await call(owner, "display.pin_widget", ["title": "No"])
        XCTAssertEqual(disabled["error"] as? String, "Unavailable")
    }

    func testShelfUsesExistingFilePolicyAndSurfaceCap() async throws {
        let host = Host()
        let folder = URL(fileURLWithPath: "/tmp/workspace-shelf")
        let manager = DisplaySurfaceManager(host: host, policy: DisplayURLPolicy(allowedFolders: [folder]))
        let tools = DisplayTools(surfaces: manager)
        for urls in [[], ["https://example.com/a"], ["file:///etc/passwd"],
                     Array(repeating: folder.appendingPathComponent("a").absoluteString, count: 33)] {
            let result = await call(tools, "display.stage_files", ["urls": urls])
            XCTAssertEqual(result["error"] as? String, "Denied")
        }
        XCTAssertTrue(host.windows.isEmpty)
        for _ in 0..<9 {
            let result = await call(tools, "display.stage_files", ["urls": [folder.appendingPathComponent("a").absoluteString]])
            XCTAssertNotNil(result["id"])
        }
        XCTAssertEqual(manager.list().count, 8)
        XCTAssertTrue(host.windows[0].closed)
        let closed = await call(tools, "display.close", [:])
        XCTAssertEqual(closed["closed"] as? Int, 8)
        XCTAssertTrue(host.windows.allSatisfy(\.closed))
    }
}

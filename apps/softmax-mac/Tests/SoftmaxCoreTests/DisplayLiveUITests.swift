import XCTest
@testable import SoftmaxCore

@MainActor final class DisplayLiveUITests: XCTestCase {
    final class Window: DisplaySurfaceWindow {
        var state: DisplayUIState?
        var events: (@MainActor (DisplayUIEvent) -> Void)?
        var closed = false
        func close() { closed = true; events = nil }
        func updateUI(_ state: DisplayUIState) -> Bool { self.state = state; return !closed }
        func configureUIEvents(_ handler: @escaping @MainActor (DisplayUIEvent) -> Void) { events = handler }
    }
    final class Host: DisplaySurfaceHost {
        let window = Window()
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow { window }
    }
    func testBoundsAndPatch() throws {
        let state = try DisplayUIState(["count": 1, "remove": true])
        let patched = try state.patching(DisplayUIState(["count": 2, "remove": NSNull()]))
        XCTAssertEqual(patched.object["count"] as? Int, 2)
        XCTAssertNil(patched.object["remove"])
        XCTAssertThrowsError(try DisplayUIState(["large": String(repeating: "x", count: 32768)]))
        XCTAssertThrowsError(try DisplayLiveUI(html: "", state: state).validate())
        XCTAssertThrowsError(try DisplayLiveUI(html: String(repeating: "x", count: 131073), state: state).validate())
        XCTAssertThrowsError(try DisplayUIEvent(name: "tool.execute", payload: state))
        XCTAssertThrowsError(try DisplayUIEvent(name: "click", payload: DisplayUIState(["x": String(repeating: "a", count: 4096)])))
    }
    func testOwnedUpdatesAndCloseFenceEvents() async throws {
        let host = Host(), manager = DisplaySurfaceManager(host: Host())
        let owned = DisplaySurfaceManager(host: host)
        let tools = DisplayTools(surfaces: owned).toolSet.tools
        func call(_ name: String, _ args: [String: Any]) async throws -> [String: Any] {
            try await XCTUnwrap(tools.first { $0.name == name }).perform(args)
        }
        let result = try await call("display.show_ui", ["html": "<button>OK</button>", "state": ["count": 1]])
        let text = try XCTUnwrap(result["id"] as? String), id = try XCTUnwrap(UUID(uuidString: text))
        let update = try await call("display.update_ui", ["id": text, "state": ["count": 2]])
        XCTAssertEqual(update["id"] as? String, text)
        XCTAssertEqual(host.window.state?.object["count"] as? Int, 2)
        let foreign = try owned.open(.text("not an owned UI"))
        let denied = try await call("display.update_ui", ["id": foreign.uuidString, "state": [:]])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        XCTAssertFalse(try manager.updateUI(id, state: DisplayUIState([:])))
        var events = 0
        owned.onUIEvent = { receivedID, _ in XCTAssertEqual(receivedID, id); events += 1 }
        let callback = try XCTUnwrap(host.window.events)
        let event = try DisplayUIEvent(name: "click", payload: DisplayUIState(["value": true]))
        callback(event); XCTAssertEqual(events, 1)
        owned.close(id)
        callback(event); XCTAssertEqual(events, 1)
        XCTAssertTrue(host.window.closed)
        owned.setEnabled(false)
        XCTAssertThrowsError(try owned.updateUI(id, state: DisplayUIState([:])))
    }
}

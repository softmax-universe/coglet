import Foundation
import XCTest
@testable import SoftmaxCore

@MainActor final class DisplayImageEditTests: XCTestCase {
    final class Window: DisplaySurfaceWindow {
        var recipe = DisplayImageEdit()
        var closed = false
        func close() { closed = true }
        func updateImageEdit(_ recipe: DisplayImageEdit) -> Bool { self.recipe = recipe; return true }
    }
    final class Host: DisplaySurfaceHost {
        var windows: [Window] = []
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            let window = Window(); windows.append(window); return window
        }
    }
    func testRecipeBoundsAndRoundTrip() throws {
        let recipe = DisplayImageEdit(crop: .init(x: 0.25, y: 0.25, width: 0.5, height: 0.5), outputWidth: 640,
            annotations: [.init(kind: .text, rect: .full, text: "Label")])
        try recipe.validate()
        XCTAssertEqual(try JSONDecoder().decode(DisplayImageEdit.self, from: JSONEncoder().encode(recipe)), recipe)
        for bad in [Double.nan, .infinity, -1, 1.1] {
            XCTAssertThrowsError(try DisplayImageEdit(crop: .init(x: bad, y: 0, width: 1, height: 1)).validate())
        }
        XCTAssertThrowsError(try DisplayImageEdit(crop: .init(x: 0, y: 0, width: 0, height: 1)).validate())
        for width in [0, 4097] { XCTAssertThrowsError(try DisplayImageEdit(outputWidth: width).validate()) }
        XCTAssertThrowsError(try DisplayImageEdit(annotations: [.init(kind: .text, rect: .full)]).validate())
        XCTAssertThrowsError(try DisplayImageEdit(annotations: Array(repeating: .init(kind: .box, rect: .full), count: 101)).validate())
    }
    func testToolsEnforceOwnershipPolicyAndDisablement() async throws {
        let host = Host(), url = URL(string: "https://example.com/image.png")!
        let manager = DisplaySurfaceManager(host: host)
        let tools = DisplayTools(surfaces: manager).toolSet.tools
        func invoke(_ name: String, _ args: [String: Any]) async throws -> [String: Any] {
            try await XCTUnwrap(tools.first { $0.name == name }).perform(args)
        }
        let denied = try await invoke("display.edit_image", ["url": "file:///etc/passwd"])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        let shown = try await invoke("display.edit_image", ["url": url.absoluteString])
        let id = try XCTUnwrap(shown["id"] as? String)
        let foreign = try manager.open(.imageEditor(url, .init()))
        let refused = try await invoke("display.annotate_image", ["id": foreign.uuidString, "recipe": [:]])
        XCTAssertEqual(refused["error"] as? String, "Denied")
        let updated = try await invoke("display.annotate_image", ["id": id, "recipe": ["outputWidth": 640]])
        XCTAssertEqual(updated["id"] as? String, id)
        XCTAssertEqual(host.windows[0].recipe.outputWidth, 640)
        do {
            _ = try await invoke("display.annotate_image", ["id": id, "recipe": ["outputWidth": -1]])
            XCTFail("Invalid recipe admitted")
        } catch {}
        XCTAssertEqual(host.windows[0].recipe.outputWidth, 640)
        let imageID = try manager.open(.image(url))
        XCTAssertFalse(try manager.updateImageEdit(imageID, recipe: .init()))
        manager.setEnabled(false)
        XCTAssertTrue(host.windows.allSatisfy(\.closed))
        let unavailable = try await invoke("display.annotate_image", ["id": id, "recipe": [:]])
        XCTAssertEqual(unavailable["error"] as? String, "Unavailable")
    }
}

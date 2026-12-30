import XCTest
@testable import SoftmaxCore

final class DisplayImageCollectionTests: XCTestCase {
    func testGalleryActionsAndZoomBounds() {
        var state = ImageGalleryState(count: 3)
        state.step(-1); XCTAssertEqual(state.selected, 2)
        XCTAssertEqual(state.comparisonIndex, 0)
        state.setZoom(100); XCTAssertEqual(state.zoom, 8)
        state.setZoom(0); XCTAssertEqual(state.zoom, 0.25)
        state.setZoom(.nan); XCTAssertEqual(state.zoom, 1)
        state.toggleCompare(); XCTAssertTrue(state.comparing)
        state.setZoom(2); state.step(1)
        XCTAssertEqual(state.selected, 0); XCTAssertEqual(state.zoom, 1)
        state.select(9); XCTAssertEqual(state.selected, 0)
        var single = ImageGalleryState(count: 1)
        single.toggleCompare(); single.step(-1)
        XCTAssertFalse(single.comparing); XCTAssertEqual(single.selected, 0)
    }

    func testEveryURLAndMetadataAreAdmitted() throws {
        let good = DisplayImageItem(url: URL(string: "https://example.com/a.png")!)
        let policy = DisplayURLPolicy(allowedFolders: [])
        try DisplayImageCollection(images: Array(repeating: good, count: 32)).validate(policy: policy)
        for images in [[], Array(repeating: good, count: 33),
                       [good, DisplayImageItem(url: URL(string: "http://example.com/b.png")!)],
                       [DisplayImageItem(url: good.url, caption: String(repeating: "é", count: 1025))]] {
            XCTAssertThrowsError(try DisplayImageCollection(images: images).validate(policy: policy))
        }
    }

    func testParserIsStrictAndSingleImageUnchanged() throws {
        let raw = "https://example.com/a.png"
        XCTAssertNil(try AgentToolArguments.show(["kind": "image", "url": raw]).collection)
        let request = try AgentToolArguments.show(["kind": "image", "images": [["url": raw, "caption": "Literal **caption**"]], "info": true])
        XCTAssertEqual(request.collection?.images.first?.caption, "Literal **caption**")
        XCTAssertEqual(request.collection?.showsInfo, true)
        let bad: [[String: Any]] = [
            ["kind": "image", "images": []],
            ["kind": "image", "images": [["url": raw]], "url": raw],
            ["kind": "web", "images": [["url": raw]]],
            ["kind": "image", "images": [["url": raw, "unknown": "x"]]],
            ["kind": "image", "images": [["url": raw]], "info": 1],
            ["kind": "image", "url": raw, "info": true],
            ["kind": "image", "images": [["url": 1]]]
        ]
        for args in bad { XCTAssertThrowsError(try AgentToolArguments.show(args), "\(args)") }
    }

    @MainActor func testDeniedGalleryNeverReplacesExistingSurface() async throws {
        final class Window: DisplaySurfaceWindow { func close() {} }
        final class Host: DisplaySurfaceHost {
            func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                            onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow { Window() }
        }
        let manager = DisplaySurfaceManager(host: Host())
        let tools = DisplayTools(surfaces: manager)
        let show = try XCTUnwrap(tools.toolSet.tools.first { $0.name == "display.show" })
        let result = try await show.perform(["kind": "image", "url": "https://example.com/a.png"])
        let id = try XCTUnwrap(result["id"] as? String)
        let denied = try await show.perform(["kind": "image", "images": [
            ["url": "https://example.com/a.png"], ["url": "file:///etc/passwd"]], "replace_id": id])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        XCTAssertEqual(manager.list().map(\.id.uuidString), [id])
        let gallery = try await show.perform(["kind": "image", "images": [
            ["url": "https://example.com/a.png"], ["url": "https://example.com/b.png"]], "replace_id": id])
        XCTAssertNotNil(gallery["id"])
        guard case .imageCollection(let value) = manager.list().first?.content else { return XCTFail("Missing gallery") }
        XCTAssertEqual(value.images.count, 2)
        manager.setEnabled(false)
        XCTAssertTrue(manager.list().isEmpty)
    }
}

import XCTest
@testable import SoftmaxCore

@MainActor final class ScreenAnnotationToolsTests: XCTestCase {
    private final class Window: DisplaySurfaceWindow { func close() {} }
    private final class Host: DisplaySurfaceHost {
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow { Window() }
    }
    private final class Marks: ScreenAnnotationHosting {
        var shown: [ScreenAnnotations] = []
        var clears = 0
        var onScreen = true
        func show(_ annotations: ScreenAnnotations) -> Int {
            shown.append(annotations); return onScreen ? annotations.marks.count : 0
        }
        func clear() { clears += 1 }
    }

    private let frame: [String: Any] = ["x": 10, "y": 20, "width": 100, "height": 50]

    private func call(_ tools: DisplayTools, _ name: String, _ args: [String: Any]) async throws -> [String: Any] {
        let tool = try XCTUnwrap(tools.toolSet.tools.first { $0.name == name })
        return try await tool.perform(args)
    }

    func testAnnotateDecodesMarksAndDefaultsToTenSeconds() async throws {
        let manager = DisplaySurfaceManager(host: Host()), marks = Marks()
        manager.annotationHost = marks
        let result = try await call(DisplayTools(surfaces: manager), "display.annotate_screen", [
            "marks": [["kind": "arrow", "frame": frame, "tail": "top_right", "label": "Here"]], "targetFrame": frame])
        XCTAssertEqual(result["shown"] as? Int, 1)
        XCTAssertEqual(result["ttl"] as? Double, 10)
        XCTAssertEqual(marks.shown.first?.marks.first?.tail, .topRight)
        XCTAssertEqual(marks.shown.first?.targetFrame?.width, 100)
    }

    func testBadArgumentsReachNoHost() async throws {
        let manager = DisplaySurfaceManager(host: Host()), marks = Marks()
        manager.annotationHost = marks
        let tools = DisplayTools(surfaces: manager)
        let mark: [String: Any] = ["kind": "circle", "frame": frame]
        let flat: [String: Any] = ["x": 0, "y": 0, "width": 0, "height": 5]
        let bad: [[String: Any]] = [
            [:], ["marks": [Any]()], ["marks": Array(repeating: mark, count: 33)],
            ["marks": [mark], "ttl": 0.5], ["marks": [mark], "ttl": 61], ["marks": [mark], "extra": 1],
            ["marks": [mark], "targetFrame": flat], ["marks": [["kind": "circle", "frame": flat]]],
            ["marks": [["kind": "star", "frame": frame]]],
            ["marks": [["kind": "circle", "frame": frame, "label": String(repeating: "a", count: 81)]]],
        ]
        for args in bad {
            do {
                _ = try await call(tools, "display.annotate_screen", args)
                XCTFail("accepted \(args)")
            } catch {}
        }
        XCTAssertTrue(marks.shown.isEmpty)
    }

    func testOffScreenMarksAreReportedAndDisablingThePluginClears() async throws {
        let manager = DisplaySurfaceManager(host: Host()), marks = Marks()
        manager.annotationHost = marks
        let tools = DisplayTools(surfaces: manager)
        let args: [String: Any] = ["marks": [["kind": "pointer", "frame": frame]]]
        marks.onScreen = false
        let offScreen = try await call(tools, "display.annotate_screen", args)
        XCTAssertEqual(offScreen["error"] as? String, "Denied")
        _ = try await call(tools, "display.clear_annotations", [:])
        XCTAssertEqual(marks.clears, 1)
        manager.setEnabled(false)
        XCTAssertEqual(marks.clears, 2)
        let disabled = try await call(tools, "display.annotate_screen", args)
        XCTAssertEqual(disabled["error"] as? String, "Unavailable")
        XCTAssertEqual(marks.shown.count, 1)
    }

    /// The hub rejects the whole Computer registration when one offered tool is not in its list.
    func testTheHubAdmitsEveryDisplayTool() throws {
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { root.deleteLastPathComponent() }
        let source = try String(contentsOf: root.appendingPathComponent("crates/coglet-llm/src/computer/capabilities.rs"), encoding: .utf8)
        let list = try XCTUnwrap(source.components(separatedBy: "pub const CAPABILITIES").last?
            .components(separatedBy: "\n];").first)
        for name in DisplayTools.toolNames { XCTAssertTrue(list.contains("\"\(name)\""), name) }
    }
}

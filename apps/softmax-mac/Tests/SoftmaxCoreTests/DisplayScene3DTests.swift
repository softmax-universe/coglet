import Foundation
import XCTest
@testable import SoftmaxCore

@MainActor final class DisplayScene3DTests: XCTestCase {
    final class Window: DisplaySurfaceWindow {
        var closed = false
        var scene: DisplayScene3D?
        var sceneParts: [String]?
        init(parts: [String]?) { sceneParts = parts }
        func close() { closed = true }
        func updateScene(_ scene: DisplayScene3D) -> Bool { self.scene = scene; return true }
    }
    final class Host: DisplaySurfaceHost {
        var windows: [Window] = []
        var parts: [String]? = ["body"]
        func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                        onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
            let window = Window(parts: parts); windows.append(window)
            return window
        }
    }
    private let body = DisplayScene3D.Part(id: "body", shape: .box)

    func testValidation() throws {
        try DisplayScene3D(parts: [body], pins: [.init(label: "Top", part: "body")], highlight: ["body"],
                           camera: .init(part: "body", pitch: -89)).validate()
        try DisplayScene3D(model: "file:///tmp/a.usdz", highlight: ["unknown until loaded"]).validate()
        let invalid: [DisplayScene3D] = [
            .init(), .init(parts: []), .init(model: "file:///tmp/a.usdz", parts: [body]),
            .init(model: "https://example.com/a.usdz"), .init(model: "file:///tmp/a.gltf"),
            .init(parts: [body, body]), .init(parts: [.init(id: "a", shape: .box, size: [1, 0, 1])]),
            .init(parts: [.init(id: "a", shape: .box, position: [0, 0])]),
            .init(parts: [.init(id: "a", shape: .box, position: [.nan, 0, 0])]),
            .init(parts: [.init(id: "a", shape: .box, color: "red")]),
            .init(parts: [body], pins: [.init(label: "Both", position: [0, 0, 0], part: "body")]),
            .init(parts: [body], pins: [.init(label: "Neither")]),
            .init(parts: [body], highlight: ["wheel"]), .init(parts: [body], camera: .init(pitch: 90)),
            .init(parts: [body], camera: .init(distance: 0))
        ]
        for scene in invalid { XCTAssertThrowsError(try scene.validate(), "\(scene)") }
    }

    func testOrbitGesturesAndProjection() throws {
        var orbit = SceneOrbit(yaw: 0, pitch: 0, distance: 10)
        XCTAssertEqual(orbit.position.z, 10, accuracy: 1e-9)
        let center = try XCTUnwrap(orbit.project(.zero, width: 400, height: 300))
        XCTAssertEqual(center.x, 200, accuracy: 1e-9); XCTAssertEqual(center.y, 150, accuracy: 1e-9)
        let upperRight = try XCTUnwrap(orbit.project(SIMD3(1, 1, 0), width: 400, height: 300))
        XCTAssertGreaterThan(upperRight.x, 200); XCTAssertLessThan(upperRight.y, 150)
        XCTAssertNil(orbit.project(SIMD3(0, 0, 20), width: 400, height: 300))
        // Panning drags the content with the pointer.
        orbit.pan(dx: 30, dy: 20, viewHeight: 300)
        let panned = try XCTUnwrap(orbit.project(.zero, width: 400, height: 300))
        XCTAssertEqual(panned.x, 230, accuracy: 1e-6); XCTAssertEqual(panned.y, 170, accuracy: 1e-6)
        orbit.orbit(dx: 0, dy: 10_000)
        XCTAssertEqual(orbit.pitch, SceneOrbit.maxPitch)
        orbit.zoom(0); orbit.zoom(.nan)
        XCTAssertEqual(orbit.distance, 10)
        orbit.zoom(0.5)
        XCTAssertEqual(orbit.distance, 5)
    }

    func testFramingFitsPortraitAndLandscapeViewports() throws {
        for (width, height) in [(320.0, 640.0), (640.0, 320.0), (400.0, 400.0)] {
            let home = SceneOrbit.home(.init(yaw: 0, pitch: 0), center: .zero, radius: 2,
                                       width: width, height: height)
            // Sample the sphere, including the near hemisphere (not just its equator).
            for latitude in stride(from: -90.0, through: 90.0, by: 10) {
                for longitude in stride(from: 0.0, to: 360.0, by: 10) {
                    let p = latitude * .pi / 180, y = longitude * .pi / 180
                    let point = SIMD3(2 * cos(p) * sin(y), 2 * sin(p), 2 * cos(p) * cos(y))
                    let at = try XCTUnwrap(home.project(point, width: width, height: height))
                    XCTAssertTrue((0...width).contains(at.x), "horizontal clipping at \(width)x\(height)")
                    XCTAssertTrue((0...height).contains(at.y), "vertical clipping at \(width)x\(height)")
                }
            }
            let explicit = SceneOrbit.home(.init(distance: 3), center: .zero, radius: 2,
                                           width: width, height: height)
            XCTAssertEqual(explicit.distance, 3)
        }
        XCTAssertGreaterThan(SceneOrbit.framingDistance(radius: 2, width: 320, height: 640),
                             SceneOrbit.framingDistance(radius: 2))
        XCTAssertEqual(SceneOrbit.framingDistance(radius: 2, width: 0, height: 0),
                       SceneOrbit.framingDistance(radius: 2))
    }

    func testFlyToTurnsTheShortWayAndEndsExactly() {
        let start = SceneOrbit(yaw: 170, distance: 4), end = SceneOrbit(yaw: -170, distance: 8)
        let middle = start.flying(to: end, progress: 0.5)
        XCTAssertEqual(middle.yaw, 180, accuracy: 1e-9)
        XCTAssertEqual(middle.distance, 6, accuracy: 1e-9)
        XCTAssertEqual(start.flying(to: end, progress: 1), end)
        let home = SceneOrbit.home(.init(yaw: 90), center: SIMD3(1, 2, 3), radius: 2)
        XCTAssertEqual(home.target, SIMD3(1, 2, 3))
        XCTAssertEqual(home.yaw, 90)
        XCTAssertEqual(home.distance, SceneOrbit.framingDistance(radius: 2))
    }

    func testToolsShowUpdateOwnershipAndUnreadableModel() async throws {
        let host = Host()
        let manager = DisplaySurfaceManager(host: host, policy: DisplayURLPolicy(allowedFolders: []))
        let tools = DisplayTools(surfaces: manager).toolSet.tools
        func invoke(_ name: String, _ args: [String: Any]) async throws -> [String: Any] {
            try await XCTUnwrap(tools.first { $0.name == name }).perform(args)
        }
        let raw: [String: Any] = ["parts": [["id": "body", "shape": "box"]]]
        let shown = try await invoke("display.show_3d", ["scene": raw])
        let id = try XCTUnwrap(shown["id"] as? String)
        XCTAssertEqual(shown["kind"] as? String, "scene3d")
        XCTAssertEqual(shown["parts"] as? [String], ["body"])
        let updated = try await invoke("display.update_3d", ["id": id, "scene": raw])
        XCTAssertEqual(updated["id"] as? String, id)
        XCTAssertNotNil(host.windows[0].scene)
        let foreign = try manager.open(.scene3d(.init(parts: [body])))
        let denied = try await invoke("display.update_3d", ["id": foreign.uuidString, "scene": raw])
        XCTAssertEqual(denied["error"] as? String, "Denied")
        // A model outside the admitted folders never reaches a window.
        do {
            _ = try await invoke("display.show_3d", ["scene": ["model": "file:///etc/a.usdz"]])
            XCTFail("expected a refusal")
        } catch { XCTAssertEqual(error as? DisplaySurfaceError, .rejected(.fileOutsideAllowedFolders)) }
        XCTAssertEqual(host.windows.count, 2)
        host.parts = nil
        let unreadable = try await invoke("display.show_3d", ["scene": raw])
        XCTAssertEqual(unreadable["error"] as? String, "Unsupported")
        XCTAssertTrue(host.windows[2].closed)
        XCTAssertEqual(manager.list().count, 2)
    }

    func testUnreadableModelAtCapacityPreservesEverySurface() async throws {
        let host = Host()
        let folder = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
        let manager = DisplaySurfaceManager(host: host, policy: DisplayURLPolicy(allowedFolders: [folder]))
        for index in 0..<DisplaySurfaceManager.maxSurfaces {
            try manager.open(.text("Keep \(index)"))
        }
        let original = manager.list()
        let originalWindows = host.windows
        let tool = try XCTUnwrap(DisplayTools(surfaces: manager).sceneTools.first { $0.name == "display.show_3d" })
        // Admission succeeds, but the host cannot decode the missing/malformed local model.
        host.parts = nil
        let model = folder.appendingPathComponent("missing-\(UUID()).obj").absoluteString
        let result = try await tool.perform(["scene": ["model": model]])
        XCTAssertEqual(result["error"] as? String, "Unsupported")
        XCTAssertEqual(manager.list(), original)
        XCTAssertTrue(originalWindows.allSatisfy { !$0.closed })
        XCTAssertEqual(host.windows.count, DisplaySurfaceManager.maxSurfaces + 1)
        XCTAssertTrue(try XCTUnwrap(host.windows.last).closed)
        // Direct callers receive the same transactional protection.
        XCTAssertThrowsError(try manager.open(.scene3d(.init(model: model)))) {
            XCTAssertEqual($0 as? DisplaySurfaceError, .unreadableScene)
        }
        XCTAssertEqual(manager.list(), original)
        XCTAssertTrue(originalWindows.allSatisfy { !$0.closed })
        // A successfully prepared replacement still evicts exactly the oldest surface.
        host.parts = ["body"]
        let replacement = try manager.open(.scene3d(.init(parts: [body])))
        XCTAssertEqual(manager.list().map(\.id), Array(original.dropFirst().map(\.id)) + [replacement])
        XCTAssertTrue(originalWindows[0].closed)
        XCTAssertTrue(originalWindows.dropFirst().allSatisfy { !$0.closed })
    }

    /// The hub refuses the app's whole registration when it does not know one of these names.
    func testHubAllowsEveryPluginTool() throws {
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { root.deleteLastPathComponent() }
        let source = try ["computer.rs", "computer/capabilities.rs", "computer/private.rs"].map {
            try String(contentsOf: root.appendingPathComponent("crates/coglet-llm/src/" + $0), encoding: .utf8)
        }.joined()
        for name in AgentToolName.all { XCTAssertTrue(source.contains("\"\(name)\""), name) }
    }

    /// The planner refuses the whole catalog when one entry is larger than this.
    func testCatalogEntriesStayWithinThePlannerBound() throws {
        for tool in DisplayTools(surfaces: DisplaySurfaceManager(host: Host())).sceneTools {
            XCTAssertLessThanOrEqual(try JSONSerialization.data(withJSONObject: tool.entry).count, 8192)
        }
    }
}

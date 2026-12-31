import AppKit
import SceneKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class Scene3DSurfaceLayoutTests: XCTestCase {
    private let parts: [DisplayScene3D.Part] = [
        .init(id: "base", shape: .box, size: [2, 0.2, 2]),
        .init(id: "ball", shape: .sphere, position: [0, 1, 0], color: "#FF0000")
    ]

    func testHighlightPinsAndCameraUpdates() throws {
        let session = Scene3DSession(scene: DisplayScene3D(parts: parts))
        session.reducesMotion = { true }
        XCTAssertNil(session.failure)
        XCTAssertEqual(session.parts, ["base", "ball"])
        session.steer { $0.zoom(0.5) }
        let steered = session.orbit
        XCTAssertTrue(session.update(DisplayScene3D(parts: parts, pins: [.init(label: "Ball", part: "ball")],
                                                    highlight: ["ball"])))
        XCTAssertEqual(session.orbit, steered, "an unchanged camera keeps the person's view")
        XCTAssertEqual(try XCTUnwrap(session.callouts.first).point.y, 1, accuracy: 0.01)
        func emission(_ name: String) throws -> NSColor? {
            let node = try XCTUnwrap(session.graph.rootNode.childNode(withName: name, recursively: true))
            return node.geometry?.firstMaterial?.emission.contents as? NSColor
        }
        XCTAssertEqual(try emission("ball"), .systemOrange)
        XCTAssertNotEqual(try emission("base"), .systemOrange)
        XCTAssertTrue(session.update(DisplayScene3D(parts: parts, camera: .init(part: "ball", yaw: 90))))
        XCTAssertEqual(session.orbit.yaw, 90)
        XCTAssertEqual(session.orbit.target.y, 1, accuracy: 0.01)
        XCTAssertNotEqual(try emission("ball"), .systemOrange)
        session.steer { $0.orbit(dx: 40, dy: 0) }
        session.reset()
        XCTAssertEqual(session.orbit, session.home)
        session.release()
    }

    func testPortraitViewportFramesInitiallyAndOnResetWithoutOverwritingGestures() throws {
        let session = Scene3DSession(scene: DisplayScene3D(parts: [.init(id: "ball", shape: .sphere)],
                                                           camera: .init(yaw: 0, pitch: 0)))
        defer { session.release() }
        session.reducesMotion = { true }
        let view = OrbitSceneView(frame: NSRect(x: 0, y: 0, width: 320, height: 640), options: nil)
        view.session = session
        view.scene = session.graph
        view.pointOfView = session.camera
        let radius = try XCTUnwrap(session.bounds(of: "ball")).radius
        XCTAssertEqual(session.orbit.distance,
                       SceneOrbit.framingDistance(radius: radius, width: 320, height: 640), accuracy: 1e-6)
        // Check the actual SceneKit lens too, not only the overlay's projection math.
        func assertFits() {
            for x in [-0.5, 0.5] {
                for y in [-0.5, 0.5] {
                    for z in [-0.5, 0.5] {
                        let at = view.projectPoint(SCNVector3(x, y, z))
                        XCTAssertTrue((0...view.bounds.width).contains(CGFloat(at.x)))
                        XCTAssertTrue((0...view.bounds.height).contains(CGFloat(at.y)))
                    }
                }
            }
        }
        assertFits()
        session.steer { $0.orbit(dx: 30, dy: 10); $0.pan(dx: 20, dy: 10, viewHeight: 640); $0.zoom(0.5) }
        let steered = session.orbit
        view.setFrameSize(NSSize(width: 240, height: 720))
        view.layout()
        XCTAssertEqual(session.orbit, steered, "resizing must preserve manual orbit, pan and zoom")
        session.reset()
        XCTAssertEqual(session.orbit.distance,
                       SceneOrbit.framingDistance(radius: radius, width: 240, height: 720), accuracy: 1e-6)
        XCTAssertEqual(session.orbit.yaw, 0)
        XCTAssertEqual(session.orbit.target, .zero)
        assertFits()
        XCTAssertTrue(session.update(DisplayScene3D(parts: [.init(id: "ball", shape: .sphere)],
                                                   camera: .init(yaw: 0, pitch: 0, distance: 12))))
        view.setFrameSize(NSSize(width: 200, height: 720)); view.layout()
        session.reset()
        XCTAssertEqual(session.orbit.distance, 12, "explicit camera distance wins over auto framing")
        view.scene = nil
    }

    func testLocalOBJDoesNotFollowMaterialReferences() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appendingPathComponent("triangle.obj")
        try "mtllib https://example.invalid/never-fetch.mtl\no triangle\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf -3 -2 -1\n"
            .write(to: url, atomically: true, encoding: .utf8)
        let session = Scene3DSession(scene: DisplayScene3D(model: url.absoluteString))
        defer { session.release() }
        await session.finishPreparation()
        XCTAssertNil(session.failure)
        XCTAssertEqual(session.parts, ["triangle"])
        XCTAssertNotNil(session.bounds(of: "triangle"))
        let view = SCNView()
        view.scene = session.graph
        view.pointOfView = session.camera
        session.nativeView = view
        session.release(); session.release()
        XCTAssertNil(view.scene)
        XCTAssertNil(view.pointOfView)
        XCTAssertTrue(session.graph.rootNode.childNodes.isEmpty)
        XCTAssertTrue(session.callouts.isEmpty)
    }

    func testOBJGroupsFrameAndPinOnlyTheirReferencedVertices() async throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID()).obj")
        defer { try? FileManager.default.removeItem(at: url) }
        try """
        v 0 0 0
        v 2 0 0
        v 0 2 0
        v 20 0 0
        v 22 0 0
        v 20 2 0
        g left
        f 1 2 3
        g right
        f 4 5 6
        """.write(to: url, atomically: true, encoding: .utf8)
        let session = Scene3DSession(scene: DisplayScene3D(model: url.absoluteString,
            pins: [.init(label: "Left", part: "left"), .init(label: "Right", part: "right")],
            camera: .init(part: "right")))
        defer { session.release() }
        await session.finishPreparation()
        XCTAssertNil(session.failure)
        let left = try XCTUnwrap(session.bounds(of: "left"))
        let right = try XCTUnwrap(session.bounds(of: "right"))
        XCTAssertEqual(left.center.x, 1, accuracy: 0.01)
        XCTAssertEqual(right.center.x, 21, accuracy: 0.01)
        XCTAssertEqual(left.radius, sqrt(2), accuracy: 0.01)
        XCTAssertEqual(right.radius, left.radius, accuracy: 0.01)
        XCTAssertEqual(session.orbit.target.x, 21, accuracy: 0.01)
        XCTAssertEqual(session.orbit.distance, SceneOrbit.framingDistance(radius: right.radius), accuracy: 0.01)
        XCTAssertEqual(session.callouts.map { $0.point.x }, [1, 21])
        for name in ["left", "right"] {
            let node = try XCTUnwrap(session.graph.rootNode.childNode(withName: name, recursively: true))
            XCTAssertEqual(node.geometry?.sources(for: .vertex).first?.vectorCount, 3)
        }
    }

    func testAggregateOBJIndexBudgetPreservesSurfacesAtCapacity() async throws {
        final class Host: DisplaySurfaceHost {
            var windows: [AppKitDisplaySurfaceWindow] = []
            let policy: DisplayURLPolicy
            init(policy: DisplayURLPolicy) { self.policy = policy }
            func makeWindow(id: SurfaceID, content: DisplayContent, title: String,
                            onClosed: @escaping @MainActor (SurfaceID) -> Void) -> any DisplaySurfaceWindow {
                let window = AppKitDisplaySurfaceWindow(id: id, content: content, title: title,
                    policy: policy, after: nil, onClosed: onClosed)
                windows.append(window)
                return window
            }
        }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appendingPathComponent("budget.obj")
        // Two groups, each below the old per-group limit, collectively fill the budget exactly.
        let triangle = "f 1 2 3\n"
        let atLimit = "v 0 0 0\nv 1 0 0\nv 0 1 0\ng first\n"
            + String(repeating: triangle, count: 100_000) + "g second\n"
            + String(repeating: triangle, count: 100_000)
        try atLimit.write(to: url, atomically: true, encoding: .utf8)
        let session = Scene3DSession(scene: DisplayScene3D(model: url.absoluteString))
        defer { session.release() }
        await session.finishPreparation()
        XCTAssertNil(session.failure, "exact aggregate limit must remain accepted")
        XCTAssertEqual(session.parts, ["first", "second"])
        let policy = DisplayURLPolicy(allowedFolders: [folder])
        let host = Host(policy: policy)
        let manager = DisplaySurfaceManager(host: host, policy: policy)
        defer { host.windows.forEach { $0.close() } }
        for index in 0..<(DisplaySurfaceManager.maxSurfaces - 1) { try manager.open(.text("Keep \(index)")) }
        let sceneID = try manager.open(.scene3d(.init(parts: [.init(id: "keep", shape: .box)])))
        let original = manager.list()
        let originalWindows = host.windows.compactMap(\.window)
        // Also reject a quad when only one triangle remains: a face cannot overshoot the budget.
        let overBudget = [atLimit + "g third\n" + triangle,
                          String(atLimit.dropLast(triangle.count)) + "f 1 2 3 1\n"]
        for text in overBudget {
            XCTAssertLessThan(text.utf8.count, DisplayScene3D.maxModelBytes)
            try text.write(to: url, atomically: true, encoding: .utf8)
            XCTAssertTrue(try manager.updateScene(sceneID, scene: .init(model: url.absoluteString)))
            await host.windows.last?.finishScenePreparation()
            XCTAssertEqual(host.windows.last?.sceneParts, ["keep"])
            XCTAssertEqual(manager.list().map(\.id), original.map(\.id))
            XCTAssertEqual(originalWindows.count, DisplaySurfaceManager.maxSurfaces)
            for (surface, window) in zip(host.windows, originalWindows) {
                XCTAssertTrue(surface.window === window)
                XCTAssertNotNil(window.contentView, "failed admission must not close an original window")
            }
            let changedURL = folder.appendingPathComponent("changed.obj")
            try text.write(to: changedURL, atomically: true, encoding: .utf8)
            XCTAssertTrue(session.update(DisplayScene3D(model: changedURL.absoluteString)))
            await session.finishPreparation()
            XCTAssertNotNil(session.failure)
            XCTAssertEqual(session.parts, ["first", "second"], "failed update retains the loaded scene")
        }
    }

    func testUnreadableModelKeepsTheShownScene() async {
        let session = Scene3DSession(scene: DisplayScene3D(parts: parts))
        XCTAssertTrue(session.update(DisplayScene3D(model: "file:///nonexistent/model.usdz")))
        await session.finishPreparation()
        XCTAssertNotNil(session.failure)
        XCTAssertEqual(session.parts, ["base", "ball"])
        session.release()
        let broken = Scene3DSession(scene: DisplayScene3D(model: "file:///nonexistent/model.obj"))
        await broken.finishPreparation()
        XCTAssertNotNil(broken.failure)
        broken.release()
    }

    func testWindowCloseReleasesSceneAndExclusion() throws {
        let scene = DisplayScene3D(parts: parts)
        let surface = AppKitDisplaySurfaceWindow(id: UUID(), content: .scene3d(scene), title: "3D",
            policy: .standard(), after: nil, onClosed: { _ in })
        let window = try XCTUnwrap(surface.window)
        let number = window.windowNumber
        XCTAssertEqual(surface.sceneParts, ["base", "ball"])
        XCTAssertTrue(surface.updateScene(scene))
        XCTAssertTrue(SoftmaxWindowExclusionRegistry.shared.currentExcludedWindowNumbers(
            includeApplicationWindows: false).contains(number))
        surface.close(); surface.close()
        XCTAssertNil(window.contentView)
        XCTAssertFalse(surface.updateScene(scene))
        XCTAssertNil(surface.sceneParts)
        XCTAssertFalse(SoftmaxWindowExclusionRegistry.shared.currentExcludedWindowNumbers(
            includeApplicationWindows: false).contains(number))
    }

    func testSceneStaysInsideTheMinimumWindowInBothAppearancesAndEveryTextSize() throws {
        let long = String(repeating: "Long callout label ", count: 10)
        func find(_ view: NSView) -> OrbitSceneView? {
            if let scene = view as? OrbitSceneView { return scene }
            for child in view.subviews { if let scene = find(child) { return scene } }
            return nil
        }
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            for scale in [1.0, 1.3, 1.6] {
                // One per window: taking the view down releases its session.
                let session = Scene3DSession(scene: DisplayScene3D(parts: parts,
                    pins: [.init(label: long, part: "ball")]))
                defer { session.release() }
                let host = NSHostingView(rootView: Scene3DSurfaceView(session: session)
                    .environment(\.softmaxTextScale, scale))
                host.appearance = NSAppearance(named: appearance)
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                    styleMask: [.titled], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.contentView = host
                host.layoutSubtreeIfNeeded()
                let scene = try XCTUnwrap(find(host))
                let frame = scene.convert(scene.bounds, to: host)
                XCTAssertTrue(host.bounds.insetBy(dx: -0.5, dy: -0.5).contains(frame), "\(frame)")
                XCTAssertGreaterThanOrEqual(frame.height, 79.5)
                XCTAssertLessThanOrEqual(host.bounds.width, 320.5)
                XCTAssertLessThanOrEqual(host.bounds.height, 240.5)
                window.contentView = nil; window.close()
            }
        }
    }
}

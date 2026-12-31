import AppKit
import SceneKit
import SoftmaxCore
import XCTest
@testable import Softmax

/// Deliberately ignores cancellation to prove the publication fence, not just cooperative workers.
private actor HeldScenePreparation {
    private var pending: [String: CheckedContinuation<Scene3DSession.Prepared?, Never>] = [:]
    func run(_ scene: DisplayScene3D) async -> Scene3DSession.Prepared? {
        await withCheckedContinuation { pending[scene.model!] = $0 }
    }
    func contains(_ model: String) -> Bool { pending[model] != nil }
    func resume(_ model: String, success: Bool = true) {
        let root = SCNNode()
        let node = SCNNode(geometry: SCNBox(width: 1, height: 1, length: 1, chamferRadius: 0))
        node.name = model
        root.addChildNode(node)
        pending.removeValue(forKey: model)?.resume(returning: success ? .init(root: root) : nil)
    }
}

@MainActor final class Scene3DPreparationTests: XCTestCase {
    private func wait(_ held: HeldScenePreparation, for model: String) async throws {
        for _ in 0..<1000 {
            if await held.contains(model) { return }
            try await Task.sleep(for: .milliseconds(1))
        }
        XCTFail("Preparation did not start")
    }

    func testMainActorIsResponsiveAndNewerUpdateCannotPublishOldResult() async throws {
        let held = HeldScenePreparation()
        let session = Scene3DSession(scene: .init(model: "first"), prepare: { await held.run($0) })
        defer { session.release() }
        try await wait(held, for: "first")
        let ran = await Task { @MainActor in session.loading }.value
        XCTAssertTrue(ran, "another UI task runs while preparation is held")
        let oldPublication = session.publication
        XCTAssertTrue(session.update(.init(model: "second")))
        try await wait(held, for: "second")
        await held.resume("second")
        await session.finishPreparation()
        XCTAssertEqual(session.parts, ["second"])
        await held.resume("first")
        await oldPublication?.value
        XCTAssertEqual(session.parts, ["second"])
        XCTAssertFalse(session.loading)
    }

    func testCloseInvalidatesHeldPreparation() async throws {
        let held = HeldScenePreparation()
        let session = Scene3DSession(scene: .init(model: "closing"), prepare: { await held.run($0) })
        try await wait(held, for: "closing")
        let oldPublication = session.publication
        session.release()
        await held.resume("closing")
        await oldPublication?.value
        XCTAssertNil(session.description)
        XCTAssertTrue(session.graph.rootNode.childNodes.isEmpty)
        XCTAssertTrue(session.parts.isEmpty)
        XCTAssertFalse(session.loading)
    }

    func testFailedReplacementKeepsModelAndCameraUsableAndSameModelUpdateInvalidatesPending() async throws {
        let held = HeldScenePreparation()
        let original = DisplayScene3D(parts: [.init(id: "keep", shape: .box)])
        let session = Scene3DSession(scene: original, prepare: { await held.run($0) })
        defer { session.release() }
        session.reducesMotion = { true }
        let node = try XCTUnwrap(session.graph.rootNode.childNode(withName: "keep", recursively: true))
        session.steer { $0.zoom(0.5) }
        let orbit = session.orbit
        XCTAssertTrue(session.update(.init(model: "bad")))
        try await wait(held, for: "bad")
        await held.resume("bad", success: false)
        await session.finishPreparation()
        XCTAssertNotNil(session.failure)
        XCTAssertEqual(session.description, original)
        XCTAssertEqual(session.orbit, orbit)
        XCTAssertTrue(session.graph.rootNode.childNode(withName: "keep", recursively: true) === node)
        XCTAssertNotNil(session.bounds(of: "keep"))
        session.reset()
        XCTAssertEqual(session.orbit, session.home)
        XCTAssertTrue(session.update(.init(model: "obsolete")))
        try await wait(held, for: "obsolete")
        let oldPublication = session.publication
        XCTAssertTrue(session.update(original))
        await held.resume("obsolete")
        await oldPublication?.value
        XCTAssertEqual(session.description, original)
        XCTAssertEqual(session.parts, ["keep"])
    }
}

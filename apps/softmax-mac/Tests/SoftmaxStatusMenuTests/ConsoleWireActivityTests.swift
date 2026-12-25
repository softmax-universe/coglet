import SoftmaxCore
import SoftmaxRuntime
import XCTest
@testable import Softmax

/// A wire's `active` flag animates it as a flow, so it must follow activity, not availability.
@MainActor
final class ConsoleWireActivityTests: XCTestCase {
    private let wireIDs = [
        "e.op.face", "e.face.rt", "e.rt.face", "e.rt.browser", "e.rt.screen",
        "e.rt.overlay", "e.rt.mcp", "e.rt.hub", "e.hub.policy", "e.surf.mac",
    ]

    private func active(_ edges: [[String: Any]]) -> [String] {
        edges.filter { $0["active"] as? Bool == true }.compactMap { $0["id"] as? String }
    }

    private func running(talk: AppState = .idle, overlay: Bool = false) -> [[String: Any]] {
        ConsoleSnapshotBuilder.edges(runtimeState: .running, talkState: talk,
                                     overlayVisible: overlay, needsAttention: false)
    }

    func testRunningRuntimeWithNoActivityHasNoActiveWires() {
        let edges = running()
        XCTAssertEqual(edges.compactMap { $0["id"] as? String }, wireIDs)
        XCTAssertEqual(active(edges), [])
    }

    func testVoiceAndOverlayWiresFollowCurrentState() {
        XCTAssertEqual(active(running(talk: .listening)), ["e.op.face"])
        XCTAssertEqual(active(running(talk: .speaking)), ["e.rt.face"])
        for talk in AppState.allCases where talk != .listening && talk != .speaking {
            XCTAssertEqual(active(running(talk: talk)), [], talk.rawValue)
        }
        XCTAssertEqual(active(running(overlay: true)), ["e.rt.overlay"])
    }

    /// A testing shell has no screen-recording permission and no traffic.
    func testSnapshotWithoutScreenPermissionHasNoActiveWires() throws {
        let model = ShellModel(testing: true)
        XCTAssertNotEqual(model.settingsConsent.screenRecording, "granted")
        XCTAssertNil(model.attentionMessage)
        let snapshot = ConsoleSnapshotBuilder.build(model: model)
        let edges = try XCTUnwrap(snapshot["edges"] as? [[String: Any]])
        XCTAssertEqual(edges.compactMap { $0["id"] as? String }, wireIDs)
        XCTAssertEqual(active(edges), [])
    }
}

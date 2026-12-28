import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

final class GuidedPermissionsTests: XCTestCase {
    @MainActor
    func testStoppedFlowCannotBeRestartedByQueuedAdvance() async {
        var requests = 0
        let flow = GuidedPermissions(requestOverride: { _ in requests += 1 })
        let model = ShellModel()
        flow.begin(model: model)
        // Same ordering as focus/skip enqueue followed by Stop: the task does
        // not execute until this actor yields, after stop invalidates the flow.
        let queued = Task { await flow.advance() }
        flow.stop()
        await queued.value
        XCTAssertNil(flow.step)
        XCTAssertEqual(requests, 0)
        XCTAssertFalse(NSApp.windows.contains { $0.title == "Softmax permissions" && $0.isVisible })
    }

    @MainActor
    func testPassedOverPermissionsAreRememberedUntilGranted() async throws {
        let suite = "GuidedPermissionsTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = ShellModel(testing: true)
        model.permissions = .init(microphone: .granted, inputMonitoring: .granted)
        let flow = GuidedPermissions(defaults: defaults, requestOverride: { _ in })
        XCTAssertEqual(flow.declined, [])
        flow.begin(model: model)
        flow.decline()
        XCTAssertEqual(flow.declined, [.accessibility, .screenRecording])
        let next = GuidedPermissions(defaults: defaults)
        XCTAssertEqual(next.declined, flow.declined, "a relaunch must not ask again")
        next.forgetDeclined(granted: [.accessibility])
        XCTAssertEqual(next.declined, [.screenRecording])
    }
}

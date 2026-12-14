import AppKit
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
}

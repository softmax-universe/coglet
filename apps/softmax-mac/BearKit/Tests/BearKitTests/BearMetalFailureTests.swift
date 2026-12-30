import MetalKit
import XCTest
@testable import BearKit

@MainActor
final class BearMetalFailureTests: XCTestCase {
    func testValidQueueWithFailedCommandBufferPausesAndReportsFallback() throws {
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice(), "requires native Metal")
        let assets = try BearAssets(folder: BearKitResources.folder, device: device)
        let controller = try BearController(assets: assets, bear: 7, scheme: "tuxedo")
        var allocations = 0
        let view = BearMetalView(controller, makeCommandBuffer: { queue in
            XCTAssertTrue(queue.device === device)
            allocations += 1
            return nil
        })
        var failures = 0
        view.onFailure = { failures += 1 }
        view.isPaused = false

        // Exercise the exact allocation path used by draw, without depending on
        // a window-server drawable being available in the test runner.
        XCTAssertNil(view.commandBufferForFrame())
        XCTAssertEqual(allocations, 1, "a valid queue reached the failing allocator")
        XCTAssertTrue(view.isPaused, "do not keep scheduling a blank face")
        XCTAssertEqual(failures, 1, "the app must switch to its classic face")
    }

    func testSuccessfulCommandBufferDoesNotReportFailureOrPause() throws {
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice(), "requires native Metal")
        let assets = try BearAssets(folder: BearKitResources.folder, device: device)
        let controller = try BearController(assets: assets, bear: 7)
        let view = BearMetalView(controller)
        var failures = 0
        view.onFailure = { failures += 1 }
        view.isPaused = false
        XCTAssertNotNil(view.commandBufferForFrame())
        XCTAssertFalse(view.isPaused)
        XCTAssertEqual(failures, 0)
    }
}

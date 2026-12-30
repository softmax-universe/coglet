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

    func testResizeTextureFailurePausesAndReportsFallback() throws {
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice())
        let allocator = BearMetalAllocator()
        let assets = try BearAssets(folder: BearKitResources.folder, device: device, allocator: allocator)
        let controller = try BearController(assets: assets, bear: 7, scheme: "tuxedo")
        let view = BearMetalView(controller)
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm,
            width: 480, height: 480, mipmapped: false)
        descriptor.usage = .renderTarget
        let target = try XCTUnwrap(device.makeTexture(descriptor: descriptor))
        let queue = try XCTUnwrap(device.makeCommandQueue())
        var failures = 0
        view.onFailure = { failures += 1 }
        allocator.allows = { $0 != .texture }
        // Repeated failures cannot strand the renderer's three frame permits:
        // these buffers deliberately never commit after encoding fails.
        for _ in 0..<4 {
            view.isPaused = false
            let buffer = try XCTUnwrap(queue.makeCommandBuffer())
            XCTAssertFalse(view.encodeFrame(into: target, commandBuffer: buffer))
            XCTAssertTrue(view.isPaused)
        }
        XCTAssertEqual(failures, 4)
        XCTAssertEqual(controller.renderer.bearNumber, 7)
        XCTAssertEqual(controller.renderer.schemeName, "tuxedo")
    }

    func testModelAndRendererAllocationsThrowInsteadOfTrapping() throws {
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice())
        for resource in [BearMetalAllocator.Resource.buffer, .texture] {
            let allocator = BearMetalAllocator()
            let assets = try BearAssets(folder: BearKitResources.folder, device: device, allocator: allocator)
            allocator.allows = { $0 != resource }
            XCTAssertThrowsError(try BearController(assets: assets, bear: 7))
        }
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

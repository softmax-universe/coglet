import MetalKit
import XCTest
@testable import BearKit

@MainActor
final class AdaptiveDrawableTests: XCTestCase {
    func testFeedbackChangesOnlyDrawableAndRespectsBackingSize() throws {
        let device = try XCTUnwrap(MTLCreateSystemDefaultDevice(), "requires native Metal")
        let assets = try BearAssets(folder: BearKitResources.folder, device: device)
        let controller = try BearController(assets: assets, bear: 7)
        let view = BearMetalView(controller)
        view.frame = CGRect(x: 0, y: 0, width: 240, height: 240)
        let bounds = view.bounds, frame = view.frame
        let native = view.convertToBacking(bounds).size
        view.updateRenderSize()
        XCTAssertFalse(view.autoResizeDrawable)
        XCTAssertEqual(view.drawableSize.width, floor(native.width))
        for _ in 0..<20 { view.recordGPUTime(0.003, frameScale: 1) }
        view.updateRenderSize()
        XCTAssertEqual(view.drawableSize.width, floor(native.width * 0.9))
        XCTAssertEqual(view.drawableSize.height, floor(native.height * 0.9))
        // Delayed completions from before the resize must not bias the next window.
        for _ in 0..<100 { view.recordGPUTime(0.003, frameScale: 1) }
        view.updateRenderSize()
        XCTAssertEqual(view.drawableSize.width, floor(native.width * 0.9))
        for _ in 0..<20 { view.recordGPUTime(0.0004, frameScale: 0.9) }
        for _ in 0..<20 { view.recordGPUTime(0.0004, frameScale: 0.9 + 0.05) }
        view.updateRenderSize()
        XCTAssertEqual(view.drawableSize.width, floor(native.width))
        XCTAssertEqual(view.bounds, bounds)
        XCTAssertEqual(view.frame, frame)
        view.frame.size = CGSize(width: 360, height: 180)
        view.updateRenderSize()
        let resized = view.convertToBacking(view.bounds).size
        XCTAssertEqual(view.drawableSize.width, floor(resized.width))
        XCTAssertEqual(view.drawableSize.height, floor(resized.height))
    }
}

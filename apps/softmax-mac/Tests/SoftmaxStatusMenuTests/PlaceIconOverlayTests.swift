import AppKit
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor
final class PlaceIconOverlayTests: XCTestCase {
    func testInlineImageReplacementFallbackAndDisconnectClearArtwork() throws {
        let model = ShellModel(testing: true)
        model.finishOnboarding()
        model.orbEnabled = true
        let overlay = DomainUpdateBubblesOverlay(model: model)
        defer { overlay.shutdown() }
        let browser = RunningCompanionApp(bundleID: "com.google.Chrome", name: "Chrome", pid: -1)
        var context = CompanionAppContext(foreground: browser, running: [browser], browserBundleID: browser.bundleID)
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 16, pixelsHigh: 16,
                                                  bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                                                  isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        let screen = try XCTUnwrap(NSScreen.main?.visibleFrame)
        let anchor = CGRect(x: screen.midX, y: screen.minY, width: 80, height: 80)
        let site = HubPlace(id: "https://example.com", name: String(repeating: "W", count: 64), icon: png, inFront: true)
        context.routerReported(places: [site])
        overlay.sync(apps: context, updates: [], anchor: anchor)
        XCTAssertNotNil(overlay.state.images[site.id])
        XCTAssertTrue(overlay.state.icons[0].label.hasSuffix("(example.com)"))
        let frame = try XCTUnwrap(overlay.visibleFrame)
        XCTAssertTrue(screen.insetBy(dx: -1, dy: -1).contains(frame))
        XCTAssertEqual(frame.width, CompanionIconLayout.rowWidth(overlay.state.icons))

        context.routerReported(places: [.init(id: site.id, name: "Example", icon: nil, inFront: true)])
        overlay.sync(apps: context, updates: [], anchor: anchor)
        XCTAssertTrue(overlay.state.images.isEmpty, "never reuse a previous site's image or the browser image")
        XCTAssertEqual(overlay.state.icons[0].symbol, "E")
        context.routerReported(places: [])
        overlay.sync(apps: context, updates: [], anchor: anchor)
        XCTAssertEqual(overlay.state.icons[0].id, browser.bundleID)
        context.routerDisconnected()
        overlay.sync(apps: context, updates: [], anchor: anchor)
        XCTAssertNil(overlay.state.icons[0].place)
        XCTAssertFalse(overlay.state.images.keys.contains(site.id))
    }
}

import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class ImageGalleryLayoutTests: XCTestCase {
    func testMetadataAtMinimumSizeAndLargeTextInBothAppearances() throws {
        let item = DisplayImageItem(url: URL(string: "https://example.com/" + String(repeating: "long", count: 100))!,
                                    title: "Image title", caption: String(repeating: "A long caption. ", count: 80),
                                    source: "Source metadata")
        for dark in [false, true] {
            for scale in [1.0, 1.6] {
                let host = NSHostingView(rootView: ImageInfoOverlay(item: item, dimensions: "1200 × 800 pixels")
                    .font(.system(size: SoftmaxDesignTokens.fontBody * scale))
                    .environment(\.colorScheme, dark ? .dark : .light))
                host.sizingOptions = []
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 144, height: 90),
                                      styleMask: [.titled], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                window.contentView = host
                window.setContentSize(NSSize(width: 144, height: 90))
                window.orderBack(nil)
                defer { window.contentView = nil; window.close() }
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
                host.layoutSubtreeIfNeeded()
                XCTAssertEqual(host.bounds.width, 144, accuracy: 0.5)
                XCTAssertEqual(host.bounds.height, 90, accuracy: 0.5)
                let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 144, pixelsHigh: 90,
                    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                    colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
                bitmap.size = host.bounds.size
                host.cacheDisplay(in: host.bounds, to: bitmap)
                func luminance(_ x: Int, _ y: Int) throws -> Double {
                    let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
                    func linear(_ c: CGFloat) -> Double {
                        c <= 0.04045 ? Double(c) / 12.92 : pow((Double(c) + 0.055) / 1.055, 2.4)
                    }
                    return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
                }
                let background = try luminance(5, 45)
                XCTAssertEqual(background < 0.5, dark)
                var contrast = 1.0
                for y in 10..<60 {
                    for x in 10..<130 {
                        let ink = try luminance(x, y)
                        contrast = max(contrast, (max(ink, background) + 0.05) / (min(ink, background) + 0.05))
                    }
                }
                XCTAssertGreaterThanOrEqual(contrast, 4.5, "1x text contrast")
            }
        }
    }

    func testGalleryFitsMinimumWindowWithoutGrowingForLongMetadata() {
        let defaults = UserDefaults.standard
        let saved = defaults.object(forKey: "textScale")
        defer { defaults.set(saved, forKey: "textScale") }
        defaults.set(1.6, forKey: "textScale")
        let collection = DisplayImageCollection(images: (0..<32).map {
            DisplayImageItem(url: URL(fileURLWithPath: "/not-admitted/\($0).png"), title: String(repeating: "Title ", count: 100))
        }, showsInfo: true)
        let host = NSHostingView(rootView: ImageSurfaceView(collection: collection, policy: DisplayURLPolicy(allowedFolders: [])))
        host.sizingOptions = []
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.setContentSize(NSSize(width: 320, height: 240))
        window.orderBack(nil)
        defer { window.contentView = nil; window.close() }
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
        host.layoutSubtreeIfNeeded()
        XCTAssertEqual(host.bounds.size, NSSize(width: 320, height: 240))
        XCTAssertLessThanOrEqual(host.fittingSize.width, 320)
        XCTAssertLessThanOrEqual(host.fittingSize.height, 240)
    }
}

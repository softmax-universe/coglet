import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class Scene3DStatusLayoutTests: XCTestCase {
    func testLoadingAndFailureInShortWindowsAtEveryTextSizeAndAppearance() throws {
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.3, 1.6] {
                for message in ["Opening 3D model…", "This model could not be opened."] {
                    let host = NSHostingView(rootView: Scene3DStatusCaption(text: message)
                        .environment(\.softmaxTextScale, scale).environment(\.colorScheme, scheme))
                    // Keep hosting size constraints enabled: fittingSize must measure the
                    // SwiftUI caption, not the zero constraint size produced by sizingOptions = [].
                    host.sizingOptions = [.intrinsicContentSize]
                    let size = CGSize(width: 320, height: 84)
                    let window = NSWindow(contentRect: CGRect(origin: .zero, size: size),
                        styleMask: [.borderless], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
                    window.contentView = host
                    host.frame = CGRect(origin: .zero, size: size)
                    window.orderBack(nil)
                    host.layoutSubtreeIfNeeded()
                    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
                    host.layoutSubtreeIfNeeded()
                    XCTAssertEqual(host.fittingSize.height, 84, accuracy: 0.5)
                    // Capture actual status ink at 1x, not a token-only contrast calculation.
                    let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil,
                        pixelsWide: 320, pixelsHigh: 84, bitsPerSample: 8, samplesPerPixel: 4,
                        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                        bytesPerRow: 0, bitsPerPixel: 0))
                    bitmap.size = size
                    host.cacheDisplay(in: host.bounds, to: bitmap)
                    let background = try luminance(bitmap, x: 2, y: 42)
                    var ink = CGRect.null
                    for y in 0..<84 {
                        for x in 0..<320 {
                            let value = try luminance(bitmap, x: x, y: y)
                            let ratio = (max(value, background) + 0.05) / (min(value, background) + 0.05)
                            if ratio >= 4.5 { ink = ink.union(CGRect(x: x, y: y, width: 1, height: 1)) }
                        }
                    }
                    XCTAssertFalse(ink.isNull, "Status must have WCAG 4.5:1 ink at 1x")
                    XCTAssertGreaterThanOrEqual(ink.minX, 11)
                    XCTAssertLessThanOrEqual(ink.maxX, 309)
                    XCTAssertGreaterThanOrEqual(ink.minY, 2)
                    XCTAssertLessThanOrEqual(ink.maxY, 82)
                    window.contentView = nil
                    window.close()
                }
            }
        }
    }

    func testLoadingAndFailureLeaveSceneInsideShortWindow() async throws {
        func sceneView(_ view: NSView) -> OrbitSceneView? {
            if let scene = view as? OrbitSceneView { return scene }
            return view.subviews.lazy.compactMap { sceneView($0) }.first
        }
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.3, 1.6] {
                for failed in [false, true] {
                    let session = Scene3DSession(scene: .init(model: "unreadable"), prepare: { _ in nil })
                    if failed { await session.finishPreparation(); XCTAssertNotNil(session.failure) }
                    else { XCTAssertTrue(session.loading) }
                    let host = NSHostingView(rootView: Scene3DSurfaceView(session: session)
                        .environment(\.softmaxTextScale, scale).environment(\.colorScheme, scheme))
                    host.sizingOptions = []
                    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                        styleMask: [.titled], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.contentView = host
                    host.layoutSubtreeIfNeeded()
                    let native = try XCTUnwrap(sceneView(host))
                    let rect = native.convert(native.bounds, to: host)
                    XCTAssertTrue(host.bounds.insetBy(dx: -0.5, dy: -0.5).contains(rect))
                    XCTAssertGreaterThanOrEqual(rect.height, 79.5)
                    XCTAssertLessThanOrEqual(host.bounds.height, 240.5)
                    session.release()
                    window.contentView = nil
                    window.close()
                }
            }
        }
    }

    private func luminance(_ bitmap: NSBitmapImageRep, x: Int, y: Int) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ value: CGFloat) -> Double {
            value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
            + 0.0722 * linear(color.blueComponent)
    }
}

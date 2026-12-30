import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class LiveStreamFailureContrastTests: XCTestCase {
    func testEveryErrorWrapsAndHasReadableInkAtOneXInAllTextSizesAndAppearances() async throws {
        let messages = ["Live video unavailable", "Microphone permission denied", "Microphone unavailable",
                        "Room audio unavailable", "Room control unavailable"]
        for scale in [1.0, 1.3, 1.6] {
            for appearance in [NSAppearance.Name.aqua, .darkAqua] {
                for message in messages {
                    let host = NSHostingView(rootView: LiveStreamFailureView(failures: [message])
                        .environment(\.softmaxTextScale, scale))
                    host.sizingOptions = []
                    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 96),
                        styleMask: [.borderless], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.appearance = NSAppearance(named: appearance)
                    window.contentView = host
                    defer { window.contentView = nil; window.close() }
                    host.frame = NSRect(x: 0, y: 0, width: 320, height: 96)
                    window.orderBack(nil)
                    host.layoutSubtreeIfNeeded()
                    try await Task.sleep(for: .milliseconds(20))
                    // Explicit pixel dimensions avoid a Retina backing scale hiding 1x contrast issues.
                    let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil,
                        pixelsWide: 320, pixelsHigh: 96, bitsPerSample: 8, samplesPerPixel: 4,
                        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
                    bitmap.size = host.bounds.size
                    host.cacheDisplay(in: host.bounds, to: bitmap)
                    let background = try luminance(bitmap, 2, 2)
                    XCTAssertLessThan(background, 0.01)
                    var readableInk = 0
                    var inkBounds = CGRect.null
                    for y in 0..<96 {
                        for x in 0..<320 {
                            let pixel = try luminance(bitmap, x, y)
                            if (pixel + 0.05) / (background + 0.05) >= 4.5 {
                                readableInk += 1
                                inkBounds = inkBounds.union(CGRect(x: x, y: y, width: 1, height: 1))
                            }
                        }
                    }
                    XCTAssertGreaterThan(readableInk, 40, "Missing readable text: \(message), \(scale), \(appearance)")
                    XCTAssertGreaterThan(inkBounds.minX, 3)
                    XCTAssertLessThan(inkBounds.maxX, 317)
                    XCTAssertGreaterThan(inkBounds.minY, 3)
                    XCTAssertLessThan(inkBounds.maxY, 93)
                    XCTAssertLessThanOrEqual(host.fittingSize.height, 96, "Entire message fits error viewport")
                }
            }
        }
    }
    private func luminance(_ bitmap: NSBitmapImageRep, _ x: Int, _ y: Int) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ c: CGFloat) -> Double {
            let c = Double(c)
            return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
    }
}

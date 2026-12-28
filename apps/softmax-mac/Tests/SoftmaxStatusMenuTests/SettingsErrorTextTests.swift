import AppKit
import SoftmaxRuntime
import SwiftUI
import XCTest
@testable import Softmax

/// Error lines in Runtime & logs and Display surfaces, and the Display surfaces URL prompt.
@MainActor
final class SettingsErrorTextTests: XCTestCase {
    /// Settings detail width at the minimum window width.
    private let size = NSSize(width: 579, height: 900)
    private let longError = String(repeating: "The runtime could not open its saved surface state. ", count: 6)
        + "/Library/Application-Support/Softmax/runtime/a-very-long-unbroken-file-name.wal"

    func testLongRuntimeErrorWrapsUnclippedWithContrast() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let runtime = RuntimeHost(directory: directory)
        let model = ShellModel(testing: true)
        try assertReadableError("Runtime & logs") { frameChanged in
            RuntimeSettings(host: runtime, openLogs: {}, restart: {}, registry: model.appControls,
                            failure: model.appControlFailure, expanded: true, errorOverride: longError,
                            errorFrameChanged: frameChanged)
        }
    }

    func testLongDisplaySurfaceErrorWrapsUnclippedWithContrast() throws {
        let model = ShellModel(testing: true)
        try assertReadableError("Display surfaces") { frameChanged in
            DisplaySurfacesSettings(model: model, failure: longError, errorFrameChanged: frameChanged)
        }
    }

    func testURLPromptGivesTheFieldTheKeyboard() {
        let prompt = DisplaySurfacesSettings.urlPrompt()
        XCTAssertTrue(prompt.alert.window.initialFirstResponder === prompt.field)
        XCTAssertTrue(prompt.alert.accessoryView === prompt.field)
        XCTAssertTrue(prompt.field.isEditable)
    }

    private func assertReadableError<Content: View>(
        _ name: String, content: (@escaping (CGRect) -> Void) -> Content
    ) throws {
        for scheme in [ColorScheme.light, .dark] {
            var heights: [CGFloat] = []
            for scale in [1.0, 1.6] {
                let label = "\(name) \(scheme) \(scale)"
                var reported: CGRect?
                let surface = scheme == .dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface
                let host = NSHostingView(rootView: content({ reported = $0 })
                    .padding(20)
                    .modifier(SoftmaxTheme(paintsBackground: false))
                    .frame(width: size.width, height: size.height, alignment: .topLeading)
                    .background(surface)
                    .environment(\.groupedSettingsText, true)
                    .environment(\.softmaxTextScale, scale)
                    .environment(\.colorScheme, scheme))
                host.sizingOptions = []
                let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                                      styleMask: [.borderless], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
                window.contentView = host
                defer { window.contentView = nil; window.close() }
                host.frame = NSRect(origin: .zero, size: size)
                window.orderBack(nil)
                host.layoutSubtreeIfNeeded()
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
                window.display()

                let frame = try XCTUnwrap(reported, label)
                // Inside the 20 pt padding, not merely inside the window.
                XCTAssertTrue(host.bounds.insetBy(dx: 19.5, dy: 19.5).contains(frame), "\(label): \(frame) in \(host.bounds)")
                let font = NSFont.systemFont(ofSize: SettingsTypography.subtitleSize * scale, weight: .semibold)
                let line = NSLayoutManager().defaultLineHeight(for: font)
                let needed = (longError as NSString).boundingRect(
                    with: NSSize(width: size.width - 40, height: .greatestFiniteMagnitude),
                    options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font]).height
                XCTAssertGreaterThan(needed, line * 2.5, "\(label): the fixture must wrap")
                // Half a line of tolerance for AppKit/SwiftUI line metrics; a lost line still fails.
                XCTAssertGreaterThanOrEqual(frame.height + line / 2, needed, "\(label): clipped")
                heights.append(frame.height)

                let bitmap = try XCTUnwrap(NSBitmapImageRep(
                    bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
                    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                    colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
                bitmap.size = host.bounds.size
                host.cacheDisplay(in: host.bounds, to: bitmap)
                let background = try luminance(bitmap, x: bitmap.pixelsWide - 4, y: bitmap.pixelsHigh - 4)
                XCTAssertEqual(background < 0.5, scheme == .dark, label)
                var best = 1.0
                for y in Int(frame.minY)..<Int(frame.maxY) {
                    for x in Int(frame.minX)..<Int(frame.maxX) {
                        let pixel = try luminance(bitmap, x: x, y: y)
                        best = max(best, (max(pixel, background) + 0.05) / (min(pixel, background) + 0.05))
                    }
                }
                XCTAssertGreaterThanOrEqual(best, 4.5, label)
            }
            XCTAssertGreaterThan(heights[1], heights[0], "\(name): the error must follow Text size")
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

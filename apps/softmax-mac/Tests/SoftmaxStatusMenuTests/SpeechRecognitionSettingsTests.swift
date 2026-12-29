import AppKit
import Speech
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

/// Denied Speech Recognition recovery at the minimum Settings detail width, rendered at 1x.
@MainActor
final class SpeechRecognitionSettingsTests: XCTestCase {
    /// Settings detail width at the minimum window width.
    private let size = NSSize(width: 579, height: 900)
    private let longError = VoiceNotices.speechPermission

    func testDeniedLineAndButtonWrapWithoutClippingWithContrast() throws {
        try assertReadableError("Speech Recognition")
    }

    func testOnlyDeniedShowsRecoveryAndReturningFromSettingsRefreshes() throws {
        var status = SFSpeechRecognizerAuthorizationStatus.notDetermined
        var textFrame: CGRect?
        var buttonFrame: CGRect?
        let host = NSHostingView(rootView: SpeechRecognitionSettings(readStatus: { status }, openSettings: {},
            textFrameChanged: { textFrame = $0 }, buttonFrameChanged: { buttonFrame = $0 }))
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        window.orderBack(nil)
        func refresh() {
            NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: nil)
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
        }
        for value in [SFSpeechRecognizerAuthorizationStatus.notDetermined, .authorized, .restricted] {
            status = value; refresh()
            XCTAssertNil(textFrame); XCTAssertNil(buttonFrame)
        }
        status = .denied; refresh()
        XCTAssertNotNil(textFrame); XCTAssertNotNil(buttonFrame)
        status = .authorized; refresh()
        XCTAssertLessThan(host.fittingSize.height, 5, "Recovery disappears after permission is allowed")
    }

    private func assertReadableError(_ name: String) throws {
        for scheme in [ColorScheme.light, .dark] {
            var heights: [CGFloat] = []
            for scale in [1.0, 1.6] {
                let label = "\(name) \(scheme) \(scale)"
                var reported: CGRect?
                var button: CGRect?
                let surface = scheme == .dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface
                let host = NSHostingView(rootView: SpeechRecognitionSettings(readStatus: { .denied }, openSettings: {},
                    textFrameChanged: { reported = $0 }, buttonFrameChanged: { button = $0 })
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
                let buttonRect = try XCTUnwrap(button, label)
                XCTAssertTrue(host.bounds.insetBy(dx: 19.5, dy: 19.5).contains(buttonRect), label)
                XCTAssertGreaterThanOrEqual(buttonRect.minY, frame.maxY, label)
                let buttonFont = NSFont.systemFont(ofSize: SettingsTypography.labelSize * scale)
                let buttonWidth = ("Open Speech Recognition Settings" as NSString).size(withAttributes: [.font: buttonFont]).width
                XCTAssertGreaterThanOrEqual(buttonRect.width, buttonWidth, label)
                XCTAssertGreaterThanOrEqual(buttonRect.height, NSLayoutManager().defaultLineHeight(for: buttonFont), label)
                // Inside the 20 pt padding, not merely inside the window.
                XCTAssertTrue(host.bounds.insetBy(dx: 19.5, dy: 19.5).contains(frame), "\(label): \(frame) in \(host.bounds)")
                let font = NSFont.systemFont(ofSize: SettingsTypography.subtitleSize * scale, weight: .semibold)
                let line = NSLayoutManager().defaultLineHeight(for: font)
                let needed = (longError as NSString).boundingRect(
                    with: NSSize(width: size.width - 40, height: .greatestFiniteMagnitude),
                    options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font]).height
                XCTAssertGreaterThan(needed, line * 1.5, "\(label): the fixture must wrap")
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

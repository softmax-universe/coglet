import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class TalkHUDModeTests: XCTestCase {
    func testBothModesDescribeRecordedKey() {
        for toggle in [false, true] {
            let idle = HUDPresentation.idle.announcement(toggleMode: toggle, hotkey: "Control Space")
            let listening = HUDPresentation.listening.announcement(toggleMode: toggle, hotkey: "Control Space")
            XCTAssertTrue(idle.contains(toggle ? "Press Control Space" : "Hold Control Space"))
            XCTAssertTrue(listening.contains(toggle ? "Press Control Space again to send" : "Release Control Space to send"))
            XCTAssertFalse(listening.contains("Right Option"))
        }
    }

    func testModeAndKeyChangesAnnounceWithoutStateTransition() {
        let model = ShellModel(testing: true)
        let original = model.toggleMode
        defer { model.toggleMode = original }
        model.toggleMode = false
        model.talkState = .listening
        let hud = TalkHUD()
        var announcements: [String] = []
        hud.announce = { announcements.append($0) }
        hud.update(model: model)
        model.toggleMode = true
        model.hotkeyName = "Control Space"
        hud.update(model: model)
        XCTAssertEqual(announcements.last, "Listening. Press Control Space again to send")
        let count = announcements.count
        hud.update(model: model)
        XCTAssertEqual(announcements.count, count, "Level ticks must not repeat announcements")
        XCTAssertEqual(model.talkState, .listening)
        hud.update(model: model, faceVisible: true)
    }

    func testPassiveFaceUpdatesCopyAndMetersWithoutShowingPanel() {
        let model = ShellModel(testing: true)
        let original = model.toggleMode
        defer { model.toggleMode = original }
        let hud = TalkHUD()
        var announcements: [String] = []
        hud.announce = { announcements.append($0) }
        for toggle in [false, true] {
            model.toggleMode = toggle
            model.hotkeyName = "Control Space"
            model.talkState = .listening
            model.level = 0.6; model.elapsed = 12
            hud.update(model: model, faceVisible: true)
            XCTAssertEqual(hud.presentation.toggleMode, toggle)
            XCTAssertEqual(hud.presentation.hotkey, "Control Space")
            XCTAssertTrue(hud.presentation.announcement.contains(toggle ? "again" : "Release"))
            XCTAssertEqual(hud.surfaceLevel, 0.6)
            XCTAssertEqual(hud.surfaceElapsed, 12)
            XCTAssertFalse(hud.surfaceVisible)
        }
        XCTAssertTrue(announcements.isEmpty, "Babybear owns announcements while the HUD is passive")
    }

    func testNativeGeometryAndOneXContrast() throws {
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.3, 1.6] {
                for toggle in [false, true] {
                    for state in [HUDPresentation.idle, .listening] {
                        var frames: [String: CGRect] = [:]
                        let size = NSSize(width: 320, height: ceil(88 * scale))
                        let content = TalkHUDView(state: state, level: 0.4, elapsed: 3599,
                            hotkey: "Control Space", toggleMode: toggle, frameChanged: { frames[$0] = $1 })
                            .environment(\.softmaxTextScale, scale).environment(\.colorScheme, scheme)
                        let host = NSHostingView(rootView: content)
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
                        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
                        window.display()
                        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil,
                            pixelsWide: 320, pixelsHigh: Int(size.height), bitsPerSample: 8,
                            samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
                        bitmap.size = size
                        host.cacheDisplay(in: host.bounds, to: bitmap)
                        let ids = state == .listening ? ["title", "timer", "instruction"] : ["title", "instruction"]
                        for id in ids {
                            let frame = try XCTUnwrap(frames[id], id)
                            XCTAssertTrue(host.bounds.insetBy(dx: 11, dy: 11).contains(frame), "\(id) \(scale): \(frame)")
                            XCTAssertGreaterThan(frame.width, 0)
                            XCTAssertGreaterThanOrEqual(frame.height + 1,
                                NSLayoutManager().defaultLineHeight(for: .systemFont(ofSize: (id == "instruction" ? SoftmaxDesignTokens.fontCaption : SoftmaxDesignTokens.fontBody) * scale)))
                            try assertContrast(bitmap, frame: frame, scheme: scheme)
                        }
                        let titleSize = (state.title as NSString).size(withAttributes: [.font:
                            NSFont.systemFont(ofSize: SoftmaxDesignTokens.fontBody * scale, weight: .semibold)])
                        XCTAssertGreaterThanOrEqual(try XCTUnwrap(frames["title"]).width + 1, titleSize.width)
                        XCTAssertGreaterThanOrEqual(try XCTUnwrap(frames["title"]).height + 1, titleSize.height)
                        if state == .listening {
                            let timerSize = ("59:59" as NSString).size(withAttributes: [.font:
                                NSFont.monospacedDigitSystemFont(ofSize: SoftmaxDesignTokens.fontBody * scale, weight: .regular)])
                            XCTAssertGreaterThanOrEqual(try XCTUnwrap(frames["timer"]).width + 1, timerSize.width)
                            XCTAssertGreaterThanOrEqual(try XCTUnwrap(frames["timer"]).height + 1, timerSize.height)
                            XCTAssertLessThanOrEqual(try XCTUnwrap(frames["title"]).maxX,
                                                     try XCTUnwrap(frames["timer"]).minX)
                        }
                        let attachment = XCTAttachment(data: try XCTUnwrap(bitmap.representation(using: .png, properties: [:])),
                                                       uniformTypeIdentifier: "public.png")
                        attachment.name = "hud-\(state)-\(toggle)-\(scheme)-\(scale)-1x"
                        attachment.lifetime = .keepAlways
                        add(attachment)
                    }
                }
            }
        }
    }

    private func assertContrast(_ bitmap: NSBitmapImageRep, frame: CGRect, scheme: ColorScheme) throws {
        func luminance(_ x: Int, _ y: Int) throws -> Double {
            let c = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
            func linear(_ v: CGFloat) -> Double {
                v <= 0.04045 ? Double(v) / 12.92 : pow((Double(v) + 0.055) / 1.055, 2.4)
            }
            return linear(c.redComponent) * 0.2126 + linear(c.greenComponent) * 0.7152 + linear(c.blueComponent) * 0.0722
        }
        let background = try luminance(160, bitmap.pixelsHigh - 5)
        XCTAssertEqual(background < 0.5, scheme == .dark)
        var inkPixels = 0
        for y in max(0, Int(frame.minY))..<min(bitmap.pixelsHigh, Int(frame.maxY)) {
            for x in max(0, Int(frame.minX))..<min(bitmap.pixelsWide, Int(frame.maxX)) {
                let ink = try luminance(x, y)
                if (max(ink, background) + 0.05) / (min(ink, background) + 0.05) >= 4.5 { inkPixels += 1 }
            }
        }
        XCTAssertGreaterThanOrEqual(inkPixels, 8, "Text must have repeated WCAG AA ink at 1x")
    }
}

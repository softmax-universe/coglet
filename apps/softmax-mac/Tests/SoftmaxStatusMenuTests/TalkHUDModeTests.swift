import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class TalkHUDModeTests: XCTestCase {
    func testAnnouncementsNameTheModeAndRecordedKey() {
        XCTAssertEqual(HUDPresentation.idle.announcement(for: .hold, hotkey: "Control Space"),
                       "Hold Control Space to talk")
        XCTAssertEqual(HUDPresentation.idle.announcement(for: .toggle, hotkey: "Control Space"),
                       "Press Control Space to talk")
        XCTAssertEqual(HUDPresentation.listening.announcement(for: .hold, hotkey: "Control Space"),
                       "Listening. Release Control Space to send")
        XCTAssertEqual(HUDPresentation.listening.announcement(for: .toggle, hotkey: "Control Space"),
                       "Listening. Press Control Space again to send")
        XCTAssertEqual(HUDPresentation.thinking.announcement(for: .toggle, hotkey: "Control Space"), "Thinking")
    }

    func testModeAndKeyChangesAnnounceWithoutStateTransition() {
        _ = NSApplication.shared
        let model = ShellModel(testing: true)
        let original = model.toggleMode
        defer { model.toggleMode = original }
        model.toggleMode = false
        model.hotkeyName = "Right Option"
        model.talkState = .listening
        let hud = TalkHUD()
        var announcements: [String] = []
        hud.announce = { announcements.append($0) }
        defer { hud.update(model: model, faceVisible: true) }
        hud.update(model: model)
        XCTAssertEqual(announcements, ["Listening. Release Right Option to send"])
        model.toggleMode = true
        hud.update(model: model)
        XCTAssertEqual(announcements.last, "Listening. Press Right Option again to send")
        model.hotkeyName = "Control Space"
        hud.update(model: model)
        XCTAssertEqual(announcements.last, "Listening. Press Control Space again to send")
        XCTAssertEqual(announcements.count, 3)
        model.level = 0.7; model.elapsed = 4
        hud.update(model: model)
        XCTAssertEqual(announcements.count, 3, "Level and timer ticks must stay silent")
    }

    func testPassiveFaceUpdatesFollowModeAndKeyWithoutShowingPanel() {
        let model = ShellModel(testing: true)
        let original = model.toggleMode
        defer { model.toggleMode = original }
        let hud = TalkHUD()
        var announcements: [String] = []
        hud.announce = { announcements.append($0) }
        model.talkState = .listening
        model.level = 0.6; model.elapsed = 12
        for (toggle, key) in [(false, "Control Space"), (true, "Control Space"), (true, "F5")] {
            model.toggleMode = toggle
            model.hotkeyName = key
            hud.update(model: model, faceVisible: true)
            XCTAssertEqual(hud.presentation.mode, toggle ? .toggle : .hold)
            XCTAssertEqual(hud.presentation.hotkey, key)
            XCTAssertEqual(hud.surfaceLevel, 0.6)
            XCTAssertEqual(hud.surfaceElapsed, 12)
            XCTAssertFalse(hud.surfaceVisible)
        }
        XCTAssertTrue(announcements.isEmpty, "Passive updates stay silent")
    }

    func testTitleAndTimerFitWithOneXContrast() throws {
        _ = NSApplication.shared
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.3, 1.6] {
                for mode in [TalkMode.hold, .toggle] {
                    for state in [HUDPresentation.idle, .listening] {
                        try assertLayout(state: state, mode: mode, scale: scale, scheme: scheme)
                    }
                }
            }
        }
    }

    private func assertLayout(state: HUDPresentation, mode: TalkMode, scale: Double, scheme: ColorScheme) throws {
        let context = "hud-\(state.rawValue)-\(mode.rawValue)-\(scheme)-\(scale)"
        var frames: [String: CGRect] = [:]
        let size = NSSize(width: 320, height: ceil(88 * scale))
        let view = TalkHUDView(state: state, level: 0.4, elapsed: 120, hotkey: "Control Space", mode: mode,
                               frameChanged: { frames[$0] = $1 })
            .environment(\.softmaxTextScale, scale).environment(\.colorScheme, scheme)
        let host = NSHostingView(rootView: view)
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
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 320,
            pixelsHigh: Int(size.height), bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
            isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = size
        host.cacheDisplay(in: host.bounds, to: bitmap)

        let font = Font.system(size: SoftmaxDesignTokens.fontBody * scale)
        let title = try XCTUnwrap(frames["title"], context)
        // The title may wrap, but must get all the height its text needs at that width.
        let titleNeeds = NSHostingController(rootView: Text(state.title(for: mode)).font(font).fontWeight(.semibold)
            .fixedSize(horizontal: false, vertical: true))
            .sizeThatFits(in: CGSize(width: title.width + 0.5, height: 10_000))
        XCTAssertGreaterThanOrEqual(title.width + 1, titleNeeds.width, context)
        XCTAssertGreaterThanOrEqual(title.height + 1, titleNeeds.height, context)
        var measured = [title]
        if state == .listening {
            let timer = try XCTUnwrap(frames["timer"], context)
            let timerNeeds = NSHostingController(rootView: Text("02:00").font(font).monospacedDigit().fixedSize())
                .sizeThatFits(in: CGSize(width: 10_000, height: 10_000))
            XCTAssertGreaterThanOrEqual(timer.width + 1, timerNeeds.width, context)
            XCTAssertGreaterThanOrEqual(timer.height + 1, timerNeeds.height, context)
            XCTAssertLessThanOrEqual(title.maxX, timer.minX, context)
            measured.append(timer)
        }
        for frame in measured {
            XCTAssertTrue(host.bounds.insetBy(dx: 11, dy: 11).contains(frame), "\(context): \(frame)")
            try assertContrast(bitmap, frame: frame, scheme: scheme, context: context)
        }
        let attachment = XCTAttachment(data: try XCTUnwrap(bitmap.representation(using: .png, properties: [:])),
                                       uniformTypeIdentifier: "public.png")
        attachment.name = "\(context)-1x"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private func assertContrast(_ bitmap: NSBitmapImageRep, frame: CGRect, scheme: ColorScheme,
                                context: String) throws {
        func luminance(_ x: Int, _ y: Int) throws -> Double {
            let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
            func linear(_ value: CGFloat) -> Double {
                value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
            }
            return linear(color.redComponent) * 0.2126 + linear(color.greenComponent) * 0.7152
                + linear(color.blueComponent) * 0.0722
        }
        let background = try luminance(160, bitmap.pixelsHigh - 5)
        XCTAssertEqual(background < 0.5, scheme == .dark, context)
        var inkPixels = 0
        for y in max(0, Int(frame.minY))..<min(bitmap.pixelsHigh, Int(frame.maxY)) {
            for x in max(0, Int(frame.minX))..<min(bitmap.pixelsWide, Int(frame.maxX)) {
                let ink = try luminance(x, y)
                if (max(ink, background) + 0.05) / (min(ink, background) + 0.05) >= 4.5 { inkPixels += 1 }
            }
        }
        XCTAssertGreaterThanOrEqual(inkPixels, 8, "\(context): text must have WCAG AA ink at 1x")
    }
}

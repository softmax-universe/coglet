import AppKit
import SwiftUI
import XCTest
import SoftmaxCore
import SoftmaxAppSurface
import CogletTypes
@testable import Softmax

@MainActor final class HandsFreeSettingsTests: XCTestCase {
    func testDefaultNeverOpensMicAndOpenStateDoesNotBorrowPlaybackPTTState() {
        let shell = ShellModel(testing: true)
        let voice = AppRealtimeVoice(shell: shell)
        defer { voice.close() }
        XCTAssertFalse(shell.handsFree)
        XCTAssertFalse(shell.handsFreeLive)
        XCTAssertFalse(voice.isOpen)
        shell.handsFree = true // No installed owner in the isolated test: never starts hardware.
        shell.handsFreeLive = true
        shell.ptt.setState(.speaking)
        XCTAssertTrue(voice.isOpen)
        shell.handsFreeLive = false
        XCTAssertFalse(voice.isOpen)
    }
    func testLocalMuteShortcutStopsLiveIndicatorSynchronously() {
        let shell = ShellModel(testing: true)
        let voice = AppRealtimeVoice(shell: shell)
        shell.realtimeVoice = voice
        defer { voice.close() }
        shell.handsFree = true
        shell.handsFreeLive = true; shell.faceHost.liveMicrophone = true
        shell.ptt.handle(.press)
        XCTAssertFalse(shell.handsFree)
        XCTAssertFalse(shell.handsFreeLive)
        XCTAssertFalse(shell.faceHost.liveMicrophone)
    }
    func testHandsFreeCatalogNeverGrantsMicrophoneOptIn() throws {
        for available in [false, true] {
            let registry = ControlRegistry(revision: 0, interactionAllowed: { _ in true }) { _ in "hotkey" }
            var enabled = false
            let view = HandsFreeSettings(enabled: Binding(get: { enabled }, set: { enabled = $0 }),
                available: available, shortcut: "Right Option", registry: registry,
                failure: { XCTFail("Registration failed: \($0)") })
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 579, height: 500),
                styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = NSHostingView(rootView: view)
            window.orderBack(nil)
            defer { window.contentView = nil; window.close() }
            let deadline = Date().addingTimeInterval(2)
            while registry.registrationInventory().isEmpty && Date() < deadline {
                RunLoop.current.run(until: Date().addingTimeInterval(0.02))
            }
            XCTAssertEqual(registry.registrationInventory().map(\.id), [HandsFreeSettings.controlID])
            let args: CBORValue = .map([.init("control", .text(HandsFreeSettings.controlID)),
                .init("verb", .text("toggle")), .init("window", .text("settings")),
                .init("value", .boolean(true))])
            XCTAssertThrowsError(try registry.prepare(args, sensitive: false))
            // Even with sensitive authority, an available control refuses the
            // adapter invocation before touching the local microphone binding.
            if available {
                let prepared = try registry.prepare(args, sensitive: true)
                XCTAssertThrowsError(try registry.perform(prepared, authorized: { true })) {
                    XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
                }
            } else {
                XCTAssertThrowsError(try registry.prepare(args, sensitive: true))
            }
            XCTAssertFalse(enabled)
        }
    }

    func testHandsFreeSettingsWrapAtMinimumDetailWidthInBothSchemes() throws {
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.6] {
                let registry = ControlRegistry(revision: 0, interactionAllowed: { _ in true }) { _ in "hotkey" }
                let view = HandsFreeSettings(enabled: .constant(false), available: true, shortcut: "Right Option",
                    registry: registry, failure: { XCTFail("Registration failed: \($0)") })
                    .modifier(SoftmaxTheme(paintsBackground: true))
                    .environment(\.softmaxTextScale, scale).environment(\.colorScheme, scheme)
                    .padding(20).frame(width: 579, alignment: .leading)
                let host = NSHostingView(rootView: view)
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 579, height: 500),
                    styleMask: [.borderless], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false; window.contentView = host
                defer { window.contentView = nil; window.close() }
                window.orderBack(nil); host.layoutSubtreeIfNeeded()
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
                XCTAssertLessThanOrEqual(host.fittingSize.width, 579.5)
                XCTAssertGreaterThan(host.fittingSize.height, 80)
                XCTAssertLessThan(host.fittingSize.height, 500)
                // Primary semantic ink on the themed surface must retain WCAG text contrast.
                let appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)!
                var foreground: NSColor!
                appearance.performAsCurrentDrawingAppearance { foreground = NSColor.labelColor.usingColorSpace(.sRGB) }
                let background = NSColor(scheme == .dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface).usingColorSpace(.sRGB)!
                func luminance(_ c: NSColor) -> Double {
                    func linear(_ x: CGFloat) -> Double { x <= 0.04045 ? Double(x) / 12.92 : pow((Double(x) + 0.055) / 1.055, 2.4) }
                    return 0.2126 * linear(c.redComponent) + 0.7152 * linear(c.greenComponent) + 0.0722 * linear(c.blueComponent)
                }
                let a = luminance(foreground), b = luminance(background)
                XCTAssertGreaterThanOrEqual((max(a, b) + 0.05) / (min(a, b) + 0.05), 4.5)
            }
        }
    }
}

import AppKit
import XCTest
@testable import Softmax

/// The menu bar of Softmax's real windows, and the activation policy while one is minimised or hidden.
@MainActor
final class WindowMenuActivationTests: XCTestCase {
    private func withWindowApp(_ body: @MainActor (AppDelegate) async throws -> Void) async throws {
        let app = NSApplication.shared
        let policy = app.activationPolicy()
        let menu = app.mainMenu
        let windowsMenu = app.windowsMenu
        let earlier = Set(app.windows.map(ObjectIdentifier.init))
        let delegate = AppDelegate(model: ShellModel(testing: true))
        delegate.activatesWindowsDuringTesting = true
        app.mainMenu = nil // no menu left from an earlier test
        app.setActivationPolicy(.accessory)
        defer {
            app.unhideWithoutActivation()
            for window in app.windows
            where !earlier.contains(ObjectIdentifier(window)) && window.styleMask.contains(.miniaturizable) {
                window.close()
            }
            app.mainMenu = menu
            app.windowsMenu = windowsMenu
            app.setActivationPolicy(policy)
        }
        try await body(delegate)
        withExtendedLifetime(delegate) {}
    }

    func testApplicationAndWindowMenus() async throws {
        try await withWindowApp { delegate in
            delegate.showSettings()
            let main = try XCTUnwrap(NSApp.mainMenu)
            let appMenu = try XCTUnwrap(main.item(withTitle: "Softmax")?.submenu)
            let windowMenu = try XCTUnwrap(main.item(withTitle: "Window")?.submenu)
            XCTAssertTrue(NSApp.windowsMenu === windowMenu)

            // By title: AppKit adds items of its own to a Window menu.
            let expected: [(NSMenu, String, Selector, String, NSEvent.ModifierFlags)] = [
                (appMenu, "Hide Softmax", #selector(NSApplication.hide(_:)), "h", .command),
                (appMenu, "Hide Others", #selector(NSApplication.hideOtherApplications(_:)), "h", [.command, .option]),
                (appMenu, "Show All", #selector(NSApplication.unhideAllApplications(_:)), "", []),
                (windowMenu, "Minimize", #selector(NSWindow.performMiniaturize(_:)), "m", .command),
                (windowMenu, "Zoom", #selector(NSWindow.performZoom(_:)), "", []),
                (windowMenu, "Bring All to Front", #selector(NSApplication.arrangeInFront(_:)), "", []),
            ]
            for (menu, title, action, key, modifiers) in expected {
                let item = try XCTUnwrap(menu.item(withTitle: title), title)
                XCTAssertEqual(item.action, action, title)
                XCTAssertEqual(item.keyEquivalent, key, title)
                if !key.isEmpty { XCTAssertEqual(item.keyEquivalentModifierMask, modifiers, title) }
            }
        }
    }

    func testMinimisedSettingsKeepsTheAppRegular() async throws {
        try await withWindowApp { delegate in
            let settings = try newWindow { delegate.showSettings() }
            let about = try newWindow { delegate.showAbout() }
            try await minimise(settings)
            try await close(about)
            XCTAssertEqual(NSApp.activationPolicy(), .regular)
            XCTAssertTrue(settings.isMiniaturized)
            try await close(settings)
            XCTAssertEqual(NSApp.activationPolicy(), .accessory, "a closed window is not open")
        }
    }

    func testMinimisedConsoleKeepsTheAppRegular() async throws {
        try await withWindowApp { delegate in
            let console = try newWindow { delegate.showConsole() }
            let about = try newWindow { delegate.showAbout() }
            try await minimise(console)
            try await close(about)
            XCTAssertEqual(NSApp.activationPolicy(), .regular)
        }
    }

    func testHiddenAppStaysRegularAndAnAskedForWindowUnhidesIt() async throws {
        try await withWindowApp { delegate in
            _ = try newWindow { delegate.showSettings() }
            let about = try newWindow { delegate.showAbout() }
            NSApp.hide(nil)
            try await waitUntil("hidden") { NSApp.isHidden }
            try await close(about)
            XCTAssertTrue(NSApp.isHidden, "a close must not unhide")
            XCTAssertEqual(NSApp.activationPolicy(), .regular)
            delegate.showSettings()
            try await waitUntil("unhidden") { !NSApp.isHidden }
        }
    }

    func testUnhidingSettlesAWindowClosedWhileHidden() async throws {
        try await withWindowApp { delegate in
            let about = try newWindow { delegate.showAbout() }
            NSApp.hide(nil)
            try await waitUntil("hidden") { NSApp.isHidden }
            try await close(about)
            XCTAssertEqual(NSApp.activationPolicy(), .regular)
            NSApp.unhideWithoutActivation()
            try await waitUntil("unhidden") { !NSApp.isHidden }
            // The test's delegate is not NSApp.delegate, so AppKit does not call it itself.
            delegate.applicationDidUnhide(Notification(name: NSApplication.didUnhideNotification))
            XCTAssertEqual(NSApp.activationPolicy(), .accessory)
        }
    }

    private func newWindow(_ open: () -> Void) throws -> NSWindow {
        let earlier = Set(NSApp.windows.map(ObjectIdentifier.init))
        open()
        return try XCTUnwrap(NSApp.windows.first {
            !earlier.contains(ObjectIdentifier($0)) && $0.isVisible && $0.styleMask.contains(.miniaturizable)
        })
    }

    private func minimise(_ window: NSWindow) async throws {
        window.miniaturize(nil)
        try await waitUntil("minimised") { window.isMiniaturized && !window.isVisible }
    }

    /// The delegate settles a close on a later main-actor turn.
    private func close(_ window: NSWindow) async throws {
        window.close()
        try await Task.sleep(for: .seconds(1))
    }

    private func waitUntil(_ what: String, _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !condition(), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertTrue(condition(), what)
    }
}

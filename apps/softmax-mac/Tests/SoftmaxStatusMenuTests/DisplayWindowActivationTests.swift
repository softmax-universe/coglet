import AppKit
import XCTest
import SoftmaxCore
@testable import Softmax

@MainActor
final class DisplayWindowActivationTests: XCTestCase {
    private func withDisplayApp(_ body: (ShellModel, AppDelegate) throws -> Void) rethrows {
        let app = NSApplication.shared
        let policy = app.activationPolicy()
        let menu = app.mainMenu
        let model = ShellModel(testing: true)
        let delegate = AppDelegate(model: model)
        delegate.activatesWindowsDuringTesting = true
        app.mainMenu = nil // no Settings/Welcome/About/Console menu left from an earlier test
        app.setActivationPolicy(.accessory)
        defer {
            model.displaySurfaces.closeAll()
            app.mainMenu = menu
            app.setActivationPolicy(policy)
        }
        try withExtendedLifetime(delegate) { try body(model, delegate) }
    }

    private func window(titled title: String) throws -> NSWindow {
        try XCTUnwrap(NSApp.windows.first { $0.title == title && $0.isVisible })
    }

    /// Activation and key status arrive as AppKit events. A synchronous test must
    /// dispatch them itself; running the run loop alone leaves them queued.
    private func waitUntilKey(_ window: NSWindow) {
        let deadline = Date(timeIntervalSinceNow: 5)
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
        while !window.isKeyWindow && Date() < deadline {
            if let event = NSApp.nextEvent(matching: .any, until: Date(timeIntervalSinceNow: 0.05),
                                           inMode: .default, dequeue: true) {
                NSApp.sendEvent(event)
            }
        }
    }

    func testOpenAndCloseButtonRestoreAccessoryPolicy() throws {
        try withDisplayApp { model, _ in
            try model.displaySurfaces.open(.text("hello"), title: "Display activation button")
            XCTAssertEqual(NSApp.activationPolicy(), .regular)
            let window = try window(titled: "Display activation button")
            XCTAssertTrue(SoftmaxWindowExclusionRegistry.shared.currentExcludedWindowNumbers(
                includeApplicationWindows: false).contains(window.windowNumber))
            window.standardWindowButton(.closeButton)?.performClick(nil)
            XCTAssertTrue(model.displaySurfaces.list().isEmpty)
            XCTAssertFalse(model.displaySurfaceHost.hasOpenWindows)
            XCTAssertEqual(NSApp.activationPolicy(), .accessory)
        }
    }

    func testManagerCloseAndLastOfSeveral() throws {
        try withDisplayApp { model, delegate in
            var activations = 0
            delegate.activateApp = { activations += 1 }
            defer { XCTAssertEqual(activations, 0, "closing a display window must not take focus") }
            let first = try model.displaySurfaces.open(.text("one"))
            let last = try model.displaySurfaces.open(.text("two"))
            XCTAssertTrue(model.displaySurfaces.close(first))
            XCTAssertEqual(NSApp.activationPolicy(), .regular)
            XCTAssertTrue(model.displaySurfaceHost.hasOpenWindows)
            XCTAssertTrue(model.displaySurfaces.close(last))
            XCTAssertEqual(NSApp.activationPolicy(), .accessory)
            XCTAssertFalse(model.displaySurfaces.close(last))
        }
    }

    func testPluginDisableAndEvictionUseTheSameLifecycle() throws {
        try withDisplayApp { model, _ in
            let first = try model.displaySurfaces.open(.text("oldest"), title: "Evicted display")
            let oldest = try window(titled: "Evicted display")
            for index in 0..<DisplaySurfaceManager.maxSurfaces {
                try model.displaySurfaces.open(.text("\(index)"))
                XCTAssertEqual(NSApp.activationPolicy(), .regular)
            }
            XCTAssertFalse(oldest.isVisible)
            XCTAssertFalse(model.displaySurfaces.list().contains { $0.id == first })
            DisplaySurfacesPlugin(manager: model.displaySurfaces).deactivate()
            XCTAssertFalse(model.displaySurfaceHost.hasOpenWindows)
            XCTAssertEqual(NSApp.activationPolicy(), .accessory)
        }
    }

    func testCommandWWithFreshMenuClosesOnlyKeyDisplayWindow() throws {
        try withDisplayApp { model, _ in
            let first = try model.displaySurfaces.open(.text("first"), title: "First command display")
            try model.displaySurfaces.open(.text("key"), title: "Key command display")
            let key = try window(titled: "Key command display")
            waitUntilKey(key)
            XCTAssertTrue(key.isKeyWindow, "active=\(NSApp.isActive) key=\(String(describing: NSApp.keyWindow)) "
                + "main=\(String(describing: NSApp.mainWindow))")
            let event = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero,
                modifierFlags: .command, timestamp: 0, windowNumber: key.windowNumber,
                context: nil, characters: "w", charactersIgnoringModifiers: "w", isARepeat: false, keyCode: 13))
            XCTAssertTrue(try XCTUnwrap(NSApp.mainMenu).performKeyEquivalent(with: event))
            XCTAssertFalse(key.isVisible)
            XCTAssertEqual(model.displaySurfaces.list().map(\.id), [first])
            XCTAssertEqual(NSApp.activationPolicy(), .regular)
            model.displaySurfaces.closeAll()
            XCTAssertEqual(NSApp.activationPolicy(), .accessory)
        }
    }
}

import AppKit
import XCTest
@testable import Softmax

/// Cmd+H in the real Console window hides Softmax; H with other modifiers goes on to the content.
@MainActor
final class ConsoleHideTests: XCTestCase {
    func testCommandHHidesTheApp() async throws {
        let app = NSApplication.shared
        let policy = app.activationPolicy()
        app.setActivationPolicy(.regular) // only such an app can be hidden
        defer { app.setActivationPolicy(policy) }
        let controller = ConsoleWindowController(model: ShellModel(testing: true), onVisibilityChanged: {})
        controller.show()
        defer {
            app.unhideWithoutActivation()
            controller.window?.close()
        }
        let window = try XCTUnwrap(controller.window)
        // Stands where the page is, to see which keys the window passes on.
        let content = KeyRecorder()
        window.contentView = content

        let others: [NSEvent.ModifierFlags] = [
            [], [.command, .shift], [.command, .option], [.command, .control], [.control], [.option],
        ]
        for flags in others { _ = try press("h", flags, in: window) }
        XCTAssertEqual(content.seen, others, "other modifiers pass through")
        try await Task.sleep(for: .seconds(1))
        XCTAssertFalse(app.isHidden, "only Cmd+H hides")

        // With Caps Lock on, the key can arrive as a capital.
        let taken: [(String, NSEvent.ModifierFlags)] = [("h", .command), ("H", [.command, .capsLock])]
        for (key, flags) in taken {
            XCTAssertTrue(try press(key, flags, in: window))
            try await waitUntil { app.isHidden }
            XCTAssertTrue(app.isHidden)
            app.unhideWithoutActivation()
            try await waitUntil { !app.isHidden && window.isVisible }
            XCTAssertFalse(app.isHidden)
        }
        XCTAssertEqual(content.seen, others, "the content never gets Cmd+H")
    }

    /// A key press as AppKit offers it to the window before the menu.
    private func press(_ key: String, _ flags: NSEvent.ModifierFlags, in window: NSWindow) throws -> Bool {
        let event = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: window.windowNumber,
            context: nil, characters: key, charactersIgnoringModifiers: key, isARepeat: false, keyCode: 4))
        return window.performKeyEquivalent(with: event)
    }

    private func waitUntil(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !condition(), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(100))
        }
    }

    private final class KeyRecorder: NSView {
        private(set) var seen: [NSEvent.ModifierFlags] = []
        override func performKeyEquivalent(with event: NSEvent) -> Bool {
            seen.append(event.modifierFlags)
            return false
        }
    }
}

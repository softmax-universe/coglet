import AppKit
import XCTest
@testable import Softmax

/// Cmd+M minimizes the real Console window; M with other modifiers leaves it on screen.
@MainActor
final class ConsoleMinimizeTests: XCTestCase {
    func testCommandMMinimizesTheWindow() async throws {
        let app = NSApplication.shared
        let policy = app.activationPolicy()
        app.setActivationPolicy(.regular) // only such an app can minimize to the Dock
        defer { app.setActivationPolicy(policy) }
        let controller = ConsoleWindowController(model: ShellModel(testing: true), onVisibilityChanged: {})
        controller.show()
        defer { controller.window?.close() }
        let window = try XCTUnwrap(controller.window)

        for flags: NSEvent.ModifierFlags in [[], [.command, .shift], [.command, .option], [.command, .control]] {
            _ = try press("m", flags, in: window)
        }
        try await Task.sleep(for: .seconds(1))
        XCTAssertFalse(window.isMiniaturized, "only Cmd+M minimizes")

        XCTAssertTrue(try press("m", .command, in: window))
        let deadline = ContinuousClock.now + .seconds(20)
        while !window.isMiniaturized, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(100))
        }
        XCTAssertTrue(window.isMiniaturized)
        window.deminiaturize(nil)
    }

    /// A key press as AppKit offers it to the window before the menu.
    private func press(_ key: String, _ flags: NSEvent.ModifierFlags, in window: NSWindow) throws -> Bool {
        let event = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: window.windowNumber,
            context: nil, characters: key, charactersIgnoringModifiers: key, isARepeat: false, keyCode: 46))
        return window.performKeyEquivalent(with: event)
    }
}

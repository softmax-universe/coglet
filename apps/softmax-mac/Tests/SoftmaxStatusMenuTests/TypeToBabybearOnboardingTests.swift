import AppKit
import XCTest
@testable import Softmax

@MainActor
final class TypeToBabybearOnboardingTests: XCTestCase {
    func testBothEntriesKeepUnfinishedWelcomeKeyAndItsDraftIntact() async throws {
        let app = NSApplication.shared
        let policy = app.activationPolicy()
        app.setActivationPolicy(.accessory)
        defer { app.setActivationPolicy(policy) }
        for entry in ["palette", "menu"] {
            for orb in [false, true] {
                let before = app.windows
                let model = ShellModel(testing: true)
                let delegate = AppDelegate(model: model)
                // Exercise the same activation policy as the real onboarding window.
                delegate.activatesWindowsDuringTesting = true
                XCTAssertEqual(model.state, .onboarding)
                model.orbEnabled = orb
                if orb { delegate.orbOverlay.setVisible(true) }
                delegate.showOnboarding()
                model.onboardingStep = 1
                let welcome = try XCTUnwrap(app.windows.first {
                    $0.identifier?.rawValue == "softmax.onboarding" && !before.contains($0)
                })
                // A real first responder in the unfinished setup window detects
                // delayed draft requests clearing responders across windows.
                let setupDraft = NSTextField(string: "Setup input")
                welcome.contentView?.addSubview(setupDraft)
                await waitUntilKey(welcome)
                XCTAssertTrue(app.keyWindow === welcome, "fixture must own the key window before invoking typing")
                XCTAssertTrue(welcome.makeFirstResponder(setupDraft))
                let responder = try XCTUnwrap(welcome.firstResponder)
                delegate.orbOverlay.bubble.draft = "Unsent message"
                let menu = SoftmaxStatusMenu(model: model, summonCoglet: {}, settings: {}, about: {},
                    quit: {}, searchCommands: {}, dismissOverlay: {},
                    typeToBabybear: { delegate.typeToBabybear() })
                defer {
                    menu.removeSnapshotStatusItem()
                    delegate.orbOverlay.dismissChat()
                    delegate.orbOverlay.setVisible(false)
                    model.faceHost.setVisible(false)
                    welcome.close()
                    for window in app.windows where !before.contains(window) { window.orderOut(nil) }
                }
                for pass in 1...2 {
                    let step = "\(entry), orb: \(orb), pass: \(pass)"
                    XCTAssertTrue(app.keyWindow === welcome, "before \(step); \(focusState(welcome))")
                    if entry == "palette" {
                        let commands = SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: {}, about: {},
                            typeToBabybear: { delegate.typeToBabybear() })
                        try XCTUnwrap(commands.first { $0.id == "type-to-babybear" }).action()
                    } else {
                        let native = menu.testMenu
                        let index = try XCTUnwrap(native.items.firstIndex {
                            $0.identifier?.rawValue == "menu.type_to_babybear"
                        })
                        native.performActionForItem(at: index)
                    }
                    // Drain asynchronous SwiftUI attachment and focus updates.
                    for _ in 0..<50 {
                        if let event = app.nextEvent(matching: .any, until: Date(), inMode: .default, dequeue: true) {
                            app.sendEvent(event)
                        }
                        app.windows.filter { $0.isVisible }.forEach { $0.contentView?.layoutSubtreeIfNeeded() }
                        try await Task.sleep(for: .milliseconds(10))
                    }
                    XCTAssertTrue(welcome.isVisible)
                    XCTAssertTrue(app.keyWindow === welcome, "after \(step); \(focusState(welcome))")
                    XCTAssertTrue(welcome.firstResponder === responder)
                    XCTAssertEqual(model.onboardingStep, 1)
                    XCTAssertEqual(delegate.orbOverlay.bubble.presentation, .composer)
                    XCTAssertNotNil(delegate.orbOverlay.chatFrame)
                    XCTAssertEqual(delegate.orbOverlay.bubble.focusRequest, 0)
                    XCTAssertEqual(delegate.orbOverlay.bubble.draft, "Unsent message")
                }
            }
        }
    }

<<<<<<< 8a04a1a39ba5d3a71ced59d6567680b3bf8ca9f9
    func testDelayedDraftRequestDoesNotClearSetupResponder() async throws {
=======
    func testNativeResponderSelectionHonorsLiveSetupPriority() throws {
        let model = ShellModel(testing: true)
        let panel = BabybearBubblePanel(contentRect: CGRect(x: 0, y: 0, width: 320, height: 100),
                                        styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        panel.allowsKeyboardFocus = { model.state != .onboarding }
        defer { panel.close() }
        let scroll = ConversationDraftEditor.makeScrollView(textScale: 1)
        let editor = try XCTUnwrap(scroll.documentView as? ConversationDraftEditor.DraftTextView)
        editor.allowsDraftFocus = { model.state != .onboarding }
        panel.contentView?.addSubview(scroll)
        panel.orderFrontRegardless()
        XCTAssertFalse(panel.canBecomeKey)
        XCTAssertFalse(editor.acceptsFirstResponder)
        XCTAssertFalse(editor.becomeFirstResponder())
        XCTAssertFalse(panel.makeFirstResponder(editor))
        XCTAssertFalse(panel.firstResponder === editor)
        // The same persistent panel/editor must work after setup completes.
        model.finishOnboarding()
        XCTAssertTrue(panel.canBecomeKey)
        XCTAssertTrue(editor.acceptsFirstResponder)
        XCTAssertTrue(panel.makeFirstResponder(editor))
        XCTAssertTrue(panel.firstResponder === editor)
    }

    func testDelayedDraftRequestDoesNotClearSetupResponder() throws {
>>>>>>> 91411fa89bba5e7fa18e28ee7058cd26c64b33e0
        let app = NSApplication.shared
        let welcome = NSWindow(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
        let chat = NSWindow(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
        welcome.isReleasedWhenClosed = false
        chat.isReleasedWhenClosed = false
        defer { welcome.close(); chat.close() }
        let policy = app.activationPolicy()
        app.setActivationPolicy(.regular)
        defer { app.setActivationPolicy(policy) }
        let setup = NSTextField(string: "Setup input")
        welcome.contentView?.addSubview(setup)
        let scroll = ConversationDraftEditor.makeScrollView(textScale: 1)
        chat.contentView?.addSubview(scroll)
        let editor = try XCTUnwrap(scroll.documentView as? ConversationDraftEditor.DraftTextView)
        // AppKit may select the first text view automatically when ordering a
        // window. Establish a distinct responder before testing our focus request.
        let chatInput = NSTextField(string: "Other input")
        chat.contentView?.addSubview(chatInput)
        chat.orderFrontRegardless()
        XCTAssertTrue(chat.makeFirstResponder(chatInput))
        let chatResponder = try XCTUnwrap(chat.firstResponder)
        XCTAssertFalse(chatResponder === editor)
        await waitUntilKey(welcome)
        XCTAssertTrue(app.keyWindow === welcome, focusState(welcome))
        XCTAssertTrue(welcome.makeFirstResponder(setup))
        let responder = welcome.firstResponder
        editor.wantsDraftFocus = true
        editor.allowsDraftFocus = { false }
        editor.focusDraftIfRequested()
        XCTAssertTrue(welcome.firstResponder === responder)
        XCTAssertTrue(chat.firstResponder === chatResponder)
        XCTAssertFalse(chat.firstResponder === editor)
    }

    /// Wait until `window` has stayed key for half a second. Sleeping lets queued
    /// main-actor work from earlier teardown run before a precondition is checked.
    private func waitUntilKey(_ window: NSWindow) async {
        let deadline = Date(timeIntervalSinceNow: 5)
        var keySince: Date?
        while Date() < deadline {
            if !window.isKeyWindow {
                keySince = nil
                NSApp.activate(ignoringOtherApps: true)
                window.makeKeyAndOrderFront(nil)
            }
            if let event = NSApp.nextEvent(matching: .any, until: Date(), inMode: .default, dequeue: true) {
                NSApp.sendEvent(event)
            }
            try? await Task.sleep(for: .milliseconds(10))
            if window.isKeyWindow {
                let since = keySince ?? Date()
                keySince = since
                if Date().timeIntervalSince(since) >= 0.5 { return }
            }
        }
    }

    private func focusState(_ welcome: NSWindow) -> String {
        let key = NSApp.keyWindow.map { "\($0.identifier?.rawValue ?? $0.title) (\(type(of: $0)))" } ?? "none"
        let front = NSWorkspace.shared.frontmostApplication?.bundleIdentifier ?? "none"
        return "active: \(NSApp.isActive), key: \(key), welcome key: \(welcome.isKeyWindow), "
            + "policy: \(NSApp.activationPolicy().rawValue), frontmost: \(front)"
    }
}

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
                welcome.makeKeyAndOrderFront(nil)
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
                for _ in 0..<2 {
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
                    XCTAssertTrue(app.keyWindow === welcome, "\(entry), orb: \(orb)")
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

    /// Escape reaches the conversation only while its panel can be key.
    func testExplicitlyOpenedChatCanTakeTheKeyboardDuringSetup() throws {
        let app = NSApplication.shared
        let before = app.windows
        let model = ShellModel(testing: true)
        let delegate = AppDelegate(model: model)
        XCTAssertEqual(model.state, .onboarding)
        defer { delegate.orbOverlay.dismissChat() }
        delegate.orbOverlay.showChat(voice: false)
        let panel = try XCTUnwrap(app.windows.first {
            $0.identifier?.rawValue == "softmax.chat" && !before.contains($0)
        })
        XCTAssertTrue(panel.canBecomeKey)
        delegate.orbOverlay.showChat(voice: false, typing: true, activate: false)
        XCTAssertFalse(panel.canBecomeKey)
    }

    func testDelayedDraftRequestDoesNotClearSetupResponder() throws {
        let app = NSApplication.shared
        let welcome = NSWindow(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
        let chat = NSWindow(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
        welcome.isReleasedWhenClosed = false
        chat.isReleasedWhenClosed = false
        defer { welcome.close(); chat.close() }
        let setup = NSTextField(string: "Setup input")
        welcome.contentView?.addSubview(setup)
        let scroll = ConversationDraftEditor.makeScrollView(textScale: 1)
        chat.contentView?.addSubview(scroll)
        let editor = try XCTUnwrap(scroll.documentView as? ConversationDraftEditor.DraftTextView)
        chat.orderFrontRegardless()
        welcome.makeKeyAndOrderFront(nil)
        XCTAssertTrue(welcome.makeFirstResponder(setup))
        let responder = welcome.firstResponder
        editor.wantsDraftFocus = true
        editor.allowsDraftFocus = { false }
        editor.focusDraftIfRequested()
        XCTAssertTrue(welcome.firstResponder === responder)
        XCTAssertFalse(chat.firstResponder === editor)
        _ = app
    }
}

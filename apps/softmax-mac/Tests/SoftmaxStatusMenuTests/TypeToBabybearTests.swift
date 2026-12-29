import AppKit
import XCTest
@testable import Softmax

@MainActor
final class TypeToBabybearTests: XCTestCase {
    func testMessageSearchPrefersTypingInsteadOfHidingBabybear() {
        for visible in [false, true] {
            var types = 0
            var hides = 0
            let commands = SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: {}, about: {},
                hideFace: visible ? { hides += 1 } : nil, typeToBabybear: { types += 1 })
            for query in ["message", "chat", "type"] {
                let first = SoftmaxCommand.matching(query, in: commands).first
                XCTAssertEqual(first?.id, "type-to-babybear", query)
                XCTAssertEqual(first?.title, "Type to Babybear")
                first?.action()
            }
            XCTAssertEqual(types, 3)
            XCTAssertEqual(hides, 0)
        }
    }

    func testDraftFocusRequestSurvivesWindowAttachment() async throws {
        _ = NSApplication.shared
        let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 320, height: 100),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let scroll = ConversationDraftEditor.makeScrollView(textScale: 1)
        let editor = try XCTUnwrap(scroll.documentView as? ConversationDraftEditor.DraftTextView)
        editor.string = "Unsent message"
        editor.wantsDraftFocus = true
        editor.focusDraftIfRequested() // no window yet; the request must survive
        XCTAssertNil(editor.window)
        window.orderFrontRegardless()
        window.contentView?.addSubview(scroll)
        for _ in 0..<100 {
            if window.firstResponder === editor { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(window.firstResponder === editor)
        XCTAssertEqual(editor.string, "Unsent message")
    }

    func testBothEntriesOpenFocusedComposerWithVisibleHiddenAndOrbBabybear() async throws {
        let app = NSApplication.shared
        let policy = app.activationPolicy()
        app.setActivationPolicy(.accessory)
        defer { app.setActivationPolicy(policy) }
        for entry in ["palette", "menu"] {
            for presence in ["visible", "hidden", "orb"] {
                let before = NSApp.windows
                let model = ShellModel(testing: true)
                model.finishOnboarding()
                let delegate = AppDelegate(model: model)
                model.orbEnabled = presence == "orb"
                if presence == "visible" { delegate.showFace() }
                if presence == "orb" { delegate.orbOverlay.setVisible(true) }
                let overlay = delegate.orbOverlay
                overlay.bubble.draft = "Unsent message"
                let menu = SoftmaxStatusMenu(model: model, summonCoglet: {}, settings: {}, about: {},
                    quit: {}, searchCommands: {}, dismissOverlay: {},
                    typeToBabybear: { delegate.typeToBabybear() })
                defer {
                    menu.removeSnapshotStatusItem()
                    overlay.dismissChat()
                    overlay.setVisible(false)
                    model.faceHost.setVisible(false)
                    for window in NSApp.windows where !before.contains(where: { $0 === window }) {
                        window.orderOut(nil)
                    }
                }
                func invoke() throws {
                    if entry == "palette" {
                        let commands = SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: {}, about: {},
                            typeToBabybear: { delegate.typeToBabybear() })
                        try XCTUnwrap(commands.first { $0.id == "type-to-babybear" }).action()
                    } else {
                        let native = menu.testMenu
                        let index = try XCTUnwrap(native.items.firstIndex { $0.identifier?.rawValue == "menu.type_to_babybear" })
                        XCTAssertEqual(native.items[index].title, "Type to Babybear")
                        native.performActionForItem(at: index)
                    }
                }
                func expectComposer() async throws {
                    try await Task.sleep(for: .milliseconds(20))
                    for _ in 0..<200 {
                        // Hosted XCTest does not run NSApplication's event loop.
                        // Deliver pending activation/key events, but do not focus
                        // the editor here: that is the command's responsibility.
                        if let event = NSApp.nextEvent(matching: .any, until: Date(),
                                                       inMode: .default, dequeue: true) {
                            NSApp.sendEvent(event)
                        }
                        NSApp.windows.filter { $0.identifier?.rawValue == "softmax.chat" && $0.isVisible }
                            .forEach { $0.contentView?.layoutSubtreeIfNeeded() }
                        if ConversationDraftEditor.draftIsFirstResponder() { break }
                        try await Task.sleep(for: .milliseconds(10))
                    }
                    let context = "\(entry), \(presence)"
                    XCTAssertEqual(overlay.bubble.presentation, .composer, context)
                    XCTAssertNotNil(overlay.chatFrame, context)
                    XCTAssertTrue(ConversationDraftEditor.draftIsFirstResponder(), context)
                    let editor = try XCTUnwrap(NSApp.keyWindow?.firstResponder as? ConversationDraftEditor.DraftTextView)
                    XCTAssertEqual(editor.string, "Unsent message", context)
                    XCTAssertEqual(overlay.bubble.draft, "Unsent message", context)
                    if presence == "orb" {
                        XCTAssertNotNil(overlay.orbFrame, context)
                        XCTAssertFalse(model.faceHost.visible, context)
                    } else {
                        XCTAssertTrue(model.faceHost.visible, context)
                    }
                }
                try invoke()
                try await expectComposer()
                // A second invocation must restore focus even when the composer already exists.
                _ = NSApp.keyWindow?.makeFirstResponder(nil)
                try invoke()
                try await expectComposer()
                overlay.dismissChat()
                try invoke()
                try await expectComposer()
            }
        }
    }
}

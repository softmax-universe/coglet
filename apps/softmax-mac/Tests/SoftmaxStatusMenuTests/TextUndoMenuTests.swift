import AppKit
import XCTest
@testable import Softmax

@MainActor
final class TextUndoMenuTests: XCTestCase {
    private func key(shift: Bool = false, window: NSWindow) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero,
            modifierFlags: shift ? [.command, .shift] : .command,
            timestamp: 0, windowNumber: window.windowNumber, context: nil,
            characters: shift ? "Z" : "z", charactersIgnoringModifiers: shift ? "Z" : "z",
            isARepeat: false, keyCode: 6))
    }

    func testInstalledMenuUndoesAndRedoesRealFieldEditing() throws {
        let previousMenu = NSApp.mainMenu
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 100),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close(); NSApp.mainMenu = previousMenu }
        let field = NSTextField(frame: NSRect(x: 20, y: 30, width: 250, height: 24))
        window.contentView?.addSubview(field)
        let menu = NSMenu()
        menu.addItem(EditMenu.item())
        NSApp.mainMenu = menu
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)
<<<<<<< f810554a10635de6b1ff34f4e3250e2d4e95e756
        // Activation/key-window delivery is asynchronous in the hosted app.
        // Without servicing the run loop, the menu searches another window's
        // responder chain even though this field has its own field editor.
        let deadline = Date().addingTimeInterval(2)
        while !window.isKeyWindow, Date() < deadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        }
        XCTAssertTrue(window.isKeyWindow)
        XCTAssertTrue(window.makeFirstResponder(field))
        XCTAssertTrue(NSApp.keyWindow === window)
        XCTAssertTrue(window.firstResponder === field.currentEditor())
=======
        XCTAssertTrue(window.makeFirstResponder(field))
        XCTAssertTrue(window.isKeyWindow)
>>>>>>> 3568915f0b7032bd2427f10e7ea5c6a40621b439
        let editor = try XCTUnwrap(field.currentEditor() as? NSTextView)
        // Use the actual field editor's input path, not a pre-seeded undo action.
        editor.insertText("hello", replacementRange: NSRange(location: 0, length: 0))
        editor.breakUndoCoalescing()
        XCTAssertEqual(editor.string, "hello")
        XCTAssertTrue(try menu.performKeyEquivalent(with: key(window: window)))
        XCTAssertEqual(editor.string, "")
        XCTAssertTrue(try menu.performKeyEquivalent(with: key(shift: true, window: window)))
        XCTAssertEqual(editor.string, "hello")
        // The app's key monitor sends this action itself, without the menu.
        let monitorUndo = try XCTUnwrap(EditMenu.action("z"))
        XCTAssertTrue(NSApp.sendAction(monitorUndo, to: nil, from: nil))
        XCTAssertEqual(editor.string, "")
        XCTAssertTrue(window.makeFirstResponder(nil))
        XCTAssertNil(EditMenu.action("z"))
        XCTAssertFalse(try menu.performKeyEquivalent(with: key(window: window)))
        XCTAssertFalse(try menu.performKeyEquivalent(with: key(shift: true, window: window)))
        let editMenu = try XCTUnwrap(menu.items.first?.submenu)
        XCTAssertFalse(try editMenu.performKeyEquivalent(with: key(window: window)))
        XCTAssertFalse(try editMenu.performKeyEquivalent(with: key(shift: true, window: window)))
        // Refocusing must restore shortcuts without opening/updating the menu.
        XCTAssertTrue(window.makeFirstResponder(field))
        let refocusedEditor = try XCTUnwrap(field.currentEditor() as? NSTextView)
        refocusedEditor.insertText("again", replacementRange: NSRange(location: 0, length: 0))
        refocusedEditor.breakUndoCoalescing()
        XCTAssertTrue(try menu.performKeyEquivalent(with: key(window: window)))
        XCTAssertEqual(refocusedEditor.string, "")
        XCTAssertTrue(try menu.performKeyEquivalent(with: key(shift: true, window: window)))
        XCTAssertEqual(refocusedEditor.string, "again")
    }

    func testDraftKeepsItsOwnKeyEquivalents() throws {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 100),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let scroll = ConversationDraftEditor.makeScrollView(textScale: 1)
        window.contentView = scroll
        let editor = try XCTUnwrap(scroll.documentView as? ConversationDraftEditor.DraftTextView)
        window.makeKeyAndOrderFront(nil)
        XCTAssertTrue(window.makeFirstResponder(editor))
        XCTAssertNil(EditMenu.action("z"))
        editor.insertText("draft", replacementRange: NSRange(location: 0, length: 0))
        editor.breakUndoCoalescing()
        XCTAssertTrue(try editor.performKeyEquivalent(with: key(window: window)))
        XCTAssertEqual(editor.string, "")
        XCTAssertTrue(try editor.performKeyEquivalent(with: key(shift: true, window: window)))
        XCTAssertEqual(editor.string, "draft")
    }
}

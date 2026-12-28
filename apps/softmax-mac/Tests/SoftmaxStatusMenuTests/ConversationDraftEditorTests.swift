import AppKit
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class ConversationDraftEditorTests: XCTestCase {
    private typealias Editor = ConversationDraftEditor.DraftTextView

    private func editor(scale: Double = 1) throws -> (NSScrollView, Editor) {
        let scroll = ConversationDraftEditor.makeScrollView(textScale: scale)
        scroll.frame = NSRect(x: 0, y: 0, width: 300, height: 72 * scale)
        return (scroll, try XCTUnwrap(scroll.documentView as? Editor))
    }

    private func assertFonts(_ editor: Editor, scale: Double, file: StaticString = #filePath, line: UInt = #line) throws {
        let expected = NSFont.preferredFont(forTextStyle: .body).pointSize * scale
        XCTAssertEqual(try XCTUnwrap(editor.font).pointSize, expected, accuracy: 0.01, file: file, line: line)
        XCTAssertEqual(try XCTUnwrap(editor.typingAttributes[.font] as? NSFont).pointSize,
                       expected, accuracy: 0.01, file: file, line: line)
        if let storage = editor.textStorage, storage.length > 0 {
            storage.enumerateAttribute(.font, in: NSRange(location: 0, length: storage.length)) { value, _, _ in
                XCTAssertEqual((value as? NSFont)?.pointSize ?? 0, expected, accuracy: 0.01, file: file, line: line)
            }
        }
    }

    func testScaledFontForEmptyTypedAndPastedDrafts() throws {
        // No placeholder is currently drawn; the empty editor's typing font is
        // also the font used for its first character and caret measurement.
        let pasteboard = NSPasteboard.general
        let saved = pasteboard.pasteboardItems?.map { item in
            item.types.compactMap { type in item.data(forType: type).map { (type, $0) } }
        } ?? []
        defer {
            pasteboard.clearContents()
            let items = saved.map { entries in
                let item = NSPasteboardItem()
                for (type, data) in entries { item.setData(data, forType: type) }
                return item
            }
            pasteboard.writeObjects(items)
        }
        for scale in [0.8, 1.0, 1.3, 1.6] {
            let (scroll, editor) = try editor(scale: scale)
            defer { withExtendedLifetime(scroll) {} }
            try assertFonts(editor, scale: scale)
            editor.insertText("Draft ", replacementRange: NSRange(location: 0, length: 0))
            try assertFonts(editor, scale: scale)
            let rich = NSAttributedString(string: "pasted", attributes: [.font: NSFont.systemFont(ofSize: 48)])
            pasteboard.clearContents()
            pasteboard.setString("pasted", forType: .string)
            pasteboard.setData(try rich.data(from: NSRange(location: 0, length: rich.length),
                documentAttributes: [.documentType: NSAttributedString.DocumentType.rtf]), forType: .rtf)
            editor.paste(nil)
            XCTAssertEqual(editor.string, "Draft pasted")
            try assertFonts(editor, scale: scale)
        }
    }

    func testScaleChangePreservesDraftAndSelection() throws {
        let (scroll, editor) = try editor()
        defer { withExtendedLifetime(scroll) {} }
        editor.updateDraft("Keep this draft 🐻", textScale: 1)
        editor.setSelectedRange(NSRange(location: 5, length: 4))
        for scale in [1.6, 0.8, 1.0] {
            editor.updateDraft(editor.string, textScale: scale)
            XCTAssertEqual(editor.string, "Keep this draft 🐻")
            XCTAssertEqual(editor.selectedRange(), NSRange(location: 5, length: 4))
            try assertFonts(editor, scale: scale)
        }
    }

    func testScaleChangeDefersUntilCompositionCommitsOrCancels() throws {
        for commit in [true, false] {
            let (scroll, editor) = try editor()
            defer { withExtendedLifetime(scroll) {} }
            editor.updateDraft("Draft ", textScale: 1)
            editor.setSelectedRange(NSRange(location: 6, length: 0))
            editor.setMarkedText("に", selectedRange: NSRange(location: 1, length: 0),
                                 replacementRange: NSRange(location: NSNotFound, length: 0))
            XCTAssertTrue(editor.hasMarkedText())
            let marked = editor.markedRange()
            let selection = editor.selectedRange()
            let composing = editor.string
            // A stale binding must not replace the marked string.
            editor.updateDraft("Draft ", textScale: 1.3)
            editor.updateDraft("Draft ", textScale: 1.6)
            XCTAssertTrue(editor.hasMarkedText())
            XCTAssertEqual(editor.markedRange(), marked)
            XCTAssertEqual(editor.selectedRange(), selection)
            XCTAssertEqual(editor.string, composing)
            if commit {
                editor.insertText("日本", replacementRange: marked)
                XCTAssertEqual(editor.string, "Draft 日本")
            } else {
                editor.unmarkText()
                XCTAssertEqual(editor.string, composing)
                XCTAssertEqual(editor.selectedRange(), selection)
            }
            XCTAssertFalse(editor.hasMarkedText())
            try assertFonts(editor, scale: 1.6)
        }
    }

    func testMeasuredHeightIncludesLineInsetsAndTrailingNewlineAtScaleExtremes() throws {
        for scale in [0.8, 1.0, 1.3, 1.6] {
            let (scroll, editor) = try editor(scale: scale)
            defer { withExtendedLifetime(scroll) {} }
            for text in ["", "Ágj 日本 🐻", "first\n", "first\nsecond"] {
                editor.updateDraft(text, textScale: scale)
                let height = editor.fittingHeight(width: 300, textScale: scale)
                let layout = try XCTUnwrap(editor.layoutManager)
                let container = try XCTUnwrap(editor.textContainer)
                let required = max(layout.defaultLineHeight(for: try XCTUnwrap(editor.font)),
                                   layout.usedRect(for: container).maxY, layout.extraLineFragmentRect.maxY)
                    + editor.textContainerInset.height * 2
                XCTAssertGreaterThanOrEqual(height, required, "\(text) at \(scale)")
                XCTAssertGreaterThanOrEqual(height, 28 * scale)
                XCTAssertLessThanOrEqual(height, 72 * scale)
            }
            editor.updateDraft(String(repeating: "wrapped draft words ", count: 80), textScale: scale)
            XCTAssertEqual(editor.fittingHeight(width: 160, textScale: scale), 72 * scale, accuracy: 0.01)
            // Long drafts retain the full document in a scroll view, not a
            // height-truncated text container.
            XCTAssertGreaterThan(try XCTUnwrap(editor.layoutManager).usedRect(for: try XCTUnwrap(editor.textContainer)).height,
                                 72 * scale)
        }
    }

    private final class State: ObservableObject {
        @Published var scale = 1.0
        @Published var text = "Live draft"
    }

    private struct Fixture: View {
        @ObservedObject var state: State
        var body: some View {
            ConversationDraftEditor(text: $state.text, focused: .constant(false), submit: {})
                .environment(\.softmaxTextScale, state.scale)
        }
    }

    func testEnvironmentChangeUpdatesAlreadyHostedEditor() throws {
        let state = State()
        let host = NSHostingView(rootView: Fixture(state: state))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 160),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = host
        defer { window.contentView = nil }
        func findEditor(_ view: NSView) -> Editor? {
            (view as? Editor) ?? view.subviews.lazy.compactMap { findEditor($0) }.first
        }
        func settle() {
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.05))
            host.layoutSubtreeIfNeeded()
        }
        settle()
        let editor = try XCTUnwrap(findEditor(host))
        editor.setSelectedRange(NSRange(location: 2, length: 3))
        state.scale = 1.6
        settle()
        XCTAssertTrue(findEditor(host) === editor)
        XCTAssertEqual(editor.string, state.text)
        XCTAssertEqual(editor.selectedRange(), NSRange(location: 2, length: 3))
        try assertFonts(editor, scale: 1.6)
    }
}

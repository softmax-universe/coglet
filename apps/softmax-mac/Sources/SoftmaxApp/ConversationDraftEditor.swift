import AppKit
import SwiftUI

/// Return submits through the same handler as Send; Shift-Return keeps multiline editing.
struct ConversationDraftEditor: NSViewRepresentable {
    @Binding var text: String
    @Binding var focused: Bool
    let submit: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        let editor = scroll.documentView as! NSTextView
        editor.isRichText = false
        editor.font = .preferredFont(forTextStyle: .body)
        editor.setAccessibilityLabel("Message draft")
        // SwiftUI's accessibilityIdentifier on the representable does not reach
        // the native document view exposed to AX and the app-control catalog.
        editor.setAccessibilityIdentifier("chat.draft")
        editor.delegate = context.coordinator
        return scroll
    }
    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let editor = scroll.documentView as? NSTextView else { return }
        if editor.string != text { editor.string = text }
        if focused, editor.window?.firstResponder !== editor {
            editor.window?.makeFirstResponder(editor)
        }
    }
    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: ConversationDraftEditor
        init(_ parent: ConversationDraftEditor) { self.parent = parent }
        func textDidChange(_ notification: Notification) {
            guard let editor = notification.object as? NSTextView else { return }
            parent.text = editor.string
        }
        func textDidBeginEditing(_ notification: Notification) { parent.focused = true }
        func textDidEndEditing(_ notification: Notification) { parent.focused = false }
        func textView(_ textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
            guard commandSelector == #selector(NSResponder.insertNewline(_:)),
                  NSApp.currentEvent?.modifierFlags.contains(.shift) != true,
                  !textView.hasMarkedText() else { return false }
            parent.submit()
            return true
        }
    }
}

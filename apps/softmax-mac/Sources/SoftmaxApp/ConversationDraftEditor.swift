import AppKit
import SwiftUI

/// Return submits through the same handler as Send; Shift-Return keeps multiline editing;
/// Escape dismisses the inline bubble. Uses an explicit TextKit 1 stack inside a scroller-less scroll view.
struct ConversationDraftEditor: NSViewRepresentable {
    @Binding var text: String
    @Binding var focused: Bool
    let submit: () -> Void
    var dismiss: () -> Void = {}
    @Environment(\.softmaxTextScale) private var textScale
    @Environment(\.colorScheme) private var colorScheme

    private var minHeight: CGFloat { 28 * textScale }
    private var maxHeight: CGFloat { 72 * textScale }

    /// Focus is read straight from AppKit so SwiftUI `@FocusState` lag can never disagree with it.
    static func draftIsFirstResponder() -> Bool {
        NSApp.keyWindow?.firstResponder is DraftTextView
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSScrollView {
        let storage = NSTextStorage()
        let layout = NSLayoutManager()
        let container = NSTextContainer(size: NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude))
        container.widthTracksTextView = true
        container.heightTracksTextView = false
        storage.addLayoutManager(layout)
        layout.addTextContainer(container)
        let editor = DraftTextView(frame: .zero, textContainer: container)
        editor.isRichText = false
        editor.allowsUndo = true
        editor.drawsBackground = false
        editor.isVerticallyResizable = true
        editor.isHorizontallyResizable = false
        editor.autoresizingMask = [.width]
        editor.font = .preferredFont(forTextStyle: .body)
        editor.textContainerInset = NSSize(width: 2, height: 4)
        editor.setAccessibilityLabel("Message draft")
        // SwiftUI's accessibilityIdentifier on the representable does not reach
        // the native document view exposed to AX and the app-control catalog.
        editor.setAccessibilityIdentifier("chat.draft")
        editor.delegate = context.coordinator
        editor.onEscape = { context.coordinator.parent.dismiss() }
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = false
        scroll.hasHorizontalScroller = false
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        scroll.documentView = editor
        scroll.appearance = NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        scroll.appearance = NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)
        guard let editor = scroll.documentView as? NSTextView else { return }
        if editor.string != text { editor.string = text }
        if focused, editor.window?.firstResponder !== editor {
            // Transfer focus: no other visible window may keep a competing responder.
            for window in NSApp.windows where window !== editor.window && window.isVisible {
                _ = window.makeFirstResponder(nil)
            }
            editor.window?.makeFirstResponder(editor)
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSScrollView, context: Context) -> CGSize? {
        // Minimum-size probes (width <= 0) must not mutate the frame.
        guard let width = proposal.width, width.isFinite else { return CGSize(width: 220 * textScale, height: minHeight) }
        if width <= 0 { return CGSize(width: 0, height: 120) }
        guard let editor = nsView.documentView as? NSTextView,
              let layout = editor.layoutManager, let container = editor.textContainer else {
            return CGSize(width: width, height: minHeight)
        }
        container.containerSize = NSSize(width: max(1, width - editor.textContainerInset.width * 2),
                                         height: CGFloat.greatestFiniteMagnitude)
        layout.ensureLayout(for: container)
        let used = layout.usedRect(for: container).height + editor.textContainerInset.height * 2
        return CGSize(width: width, height: min(max(used, minHeight), maxHeight))
    }

    final class DraftTextView: NSTextView {
        var onEscape: (() -> Void)?
        override func cancelOperation(_ sender: Any?) { onEscape?() }
        override func performKeyEquivalent(with event: NSEvent) -> Bool {
            guard event.modifierFlags.intersection(.deviceIndependentFlagsMask).contains(.command),
                  let key = event.charactersIgnoringModifiers?.lowercased() else {
                return super.performKeyEquivalent(with: event)
            }
            let shift = event.modifierFlags.contains(.shift)
            switch key {
            case "x": cut(nil); return true
            case "c": copy(nil); return true
            case "v": paste(nil); return true
            case "a": selectAll(nil); return true
            case "z": if shift { undoManager?.redo() } else { undoManager?.undo() }; return true
            default: return super.performKeyEquivalent(with: event)
            }
        }
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: ConversationDraftEditor
        init(_ parent: ConversationDraftEditor) { self.parent = parent }
        func textDidChange(_ notification: Notification) {
            guard let editor = notification.object as? NSTextView else { return }
            parent.text = editor.string
            editor.enclosingScrollView?.invalidateIntrinsicContentSize()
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

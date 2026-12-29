import AppKit
import SwiftUI

/// Return submits through the same handler as Send; Shift-Return keeps multiline editing;
/// Escape dismisses the inline bubble. Uses an explicit TextKit 1 stack inside a scroller-less scroll view.
struct ConversationDraftEditor: NSViewRepresentable {
    @Binding var text: String
    @Binding var focused: Bool
    let submit: () -> Void
    var dismiss: () -> Void = {}
    var pasteImage: (NSPasteboard) -> Bool = { _ in false }
    var allowsDraftFocus: () -> Bool = { true }
    @Environment(\.softmaxTextScale) private var textScale
    @Environment(\.colorScheme) private var colorScheme

    /// Focus is read straight from AppKit so SwiftUI `@FocusState` lag can never disagree with it.
    static func draftIsFirstResponder() -> Bool {
        NSApp.keyWindow?.firstResponder is DraftTextView
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    static func makeScrollView(textScale: Double) -> NSScrollView {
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
        editor.textContainerInset = NSSize(width: 2, height: 4)
        editor.applyTextScale(textScale)
        editor.setAccessibilityLabel("Message draft")
        // SwiftUI's accessibilityIdentifier on the representable does not reach
        // the native document view exposed to AX and the app-control catalog.
        editor.setAccessibilityIdentifier("chat.draft")
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = false
        scroll.hasHorizontalScroller = false
        scroll.drawsBackground = false
        scroll.borderType = .noBorder
        scroll.documentView = editor
        return scroll
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = Self.makeScrollView(textScale: textScale)
        let editor = scroll.documentView as? DraftTextView
        editor?.allowsDraftFocus = allowsDraftFocus
        editor?.delegate = context.coordinator
        editor?.onPasteImage = { context.coordinator.parent.pasteImage($0) }
        editor?.onEscape = { context.coordinator.parent.dismiss() }
        scroll.appearance = NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        scroll.appearance = NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)
        guard let editor = scroll.documentView as? DraftTextView else { return }
        editor.updateDraft(text, textScale: textScale)
        editor.allowsDraftFocus = allowsDraftFocus
        editor.wantsDraftFocus = focused
        if focused {
            // SwiftUI can update before the representable joins its window. Retry
            // after this update as well as on attachment, without losing the request.
            editor.focusDraftIfRequested()
            DispatchQueue.main.async { [weak editor] in editor?.focusDraftIfRequested() }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSScrollView, context: Context) -> CGSize? {
        // Minimum-size probes (width <= 0) must not mutate the frame.
        guard let width = proposal.width, width.isFinite else { return CGSize(width: 220 * textScale, height: 28 * textScale) }
        if width <= 0 { return CGSize(width: 0, height: 120) }
        guard let editor = nsView.documentView as? DraftTextView else {
            return CGSize(width: width, height: 28 * textScale)
        }
        return CGSize(width: width, height: editor.fittingHeight(width: width, textScale: textScale))
    }

    final class DraftTextView: NSTextView {
        var onPasteImage: ((NSPasteboard) -> Bool)?
        var onEscape: (() -> Void)?
        private var requestedFont: NSFont?
        var wantsDraftFocus = false
        var allowsDraftFocus: () -> Bool = { true }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            // Attachment can precede the containing panel becoming key.
            DispatchQueue.main.async { [weak self] in self?.focusDraftIfRequested() }
        }

        // AppKit also selects an initial responder while ordering a window;
        // guarding only our explicit request does not cover that path.
        override var acceptsFirstResponder: Bool { allowsDraftFocus() && super.acceptsFirstResponder }
        override func becomeFirstResponder() -> Bool {
            allowsDraftFocus() && super.becomeFirstResponder()
        }

        func focusDraftIfRequested() {
            guard allowsDraftFocus() else {
                if let window, window.firstResponder === self { window.makeFirstResponder(nil) }
                return
            }
            guard wantsDraftFocus, let window, window.isVisible,
                  window.firstResponder !== self else { return }
            // Transfer focus only once the editor has a real window. A nil
            // window must not clear the responder in some unrelated window.
            for other in NSApp.windows where other !== window && other.isVisible {
                _ = other.makeFirstResponder(nil)
            }
            window.makeFirstResponder(self)
        }

        static func bodyFont(textScale: Double) -> NSFont {
            let body = NSFont.preferredFont(forTextStyle: .body)
            return NSFont(descriptor: body.fontDescriptor, size: body.pointSize * textScale) ?? body
        }

        func updateDraft(_ text: String, textScale: Double) {
            // A binding can still contain the pre-composition value. Never replace
            // the backing string (or its attributes) under the input method.
            if !hasMarkedText(), string != text { string = text }
            applyTextScale(textScale)
        }

        func applyTextScale(_ textScale: Double) {
            requestedFont = Self.bodyFont(textScale: textScale)
            applyRequestedFont()
        }

        private func applyRequestedFont() {
            // AppKit's whole-document font setter can end marked text. Keep the
            // current font until commit/cancel, then apply the latest setting.
            guard !hasMarkedText(), let requestedFont else { return }
            if font != requestedFont {
                let selection = selectedRanges
                font = requestedFont
                selectedRanges = selection
                enclosingScrollView?.invalidateIntrinsicContentSize()
                needsDisplay = true
            }
            var attributes = typingAttributes
            attributes[.font] = requestedFont
            typingAttributes = attributes
        }

        override func unmarkText() {
            super.unmarkText()
            applyRequestedFont()
        }

        override func insertText(_ insertString: Any, replacementRange: NSRange) {
            super.insertText(insertString, replacementRange: replacementRange)
            applyRequestedFont()
        }

        override func paste(_ sender: Any?) {
            if onPasteImage?(.general) == true { return }
            // Drafts are plain text: never import the source application's font.
            pasteAsPlainText(sender)
            applyRequestedFont()
        }

        func fittingHeight(width: CGFloat, textScale: Double) -> CGFloat {
            guard let layout = layoutManager, let container = textContainer else { return 28 * textScale }
            container.containerSize = NSSize(width: max(1, width - textContainerInset.width * 2),
                                             height: CGFloat.greatestFiniteMagnitude)
            layout.ensureLayout(for: container)
            let line = layout.defaultLineHeight(for: font ?? Self.bodyFont(textScale: textScale))
            // usedRect alone omits the empty line after a trailing newline.
            let content = max(line, layout.usedRect(for: container).maxY,
                              layout.extraLineFragmentRect.maxY)
            let inset = textContainerInset.height * 2
            let minimum = max(28 * textScale, ceil(line + inset))
            let maximum = max(72 * textScale, minimum)
            return min(max(ceil(content + inset), minimum), maximum)
        }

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

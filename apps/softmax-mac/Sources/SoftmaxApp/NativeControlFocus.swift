import AppKit

/// AppKit is authoritative; SwiftUI focus bindings may lag a native focus transfer.
@MainActor enum NativeControlFocus {
    static func clearOtherWindows(except target: NSWindow? = NSApp.keyWindow) {
        for window in NSApp.windows where window !== target && window.isVisible {
            _ = window.makeFirstResponder(nil)
        }
    }

    static func isFocused(_ id: String) -> Bool {
        guard let window = NSApp.keyWindow, let responder = window.firstResponder as? NSView else { return false }
        // Text fields share a window field editor. Its delegate, not the editor's
        // ancestor chain, identifies the actual field (including secure fields).
        let owner = (responder as? NSTextView)?.delegate as? NSTextField ?? responder
        var view: NSView? = owner
        while let current = view {
            if current.accessibilityIdentifier() == id { return true }
            view = current.superview
        }
        return false
    }
}

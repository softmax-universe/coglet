import AppKit

/// SwiftUI's focus binding names the field; AppKit confirms the focus is real.
/// Neither suffices alone: a binding can stay set in a window that is no longer
/// key, and SwiftUI does not put a field's accessibility identifier on its native view.
@MainActor enum NativeControlFocus {
    static func clearOtherWindows(except target: NSWindow? = NSApp.keyWindow) {
        for window in NSApp.windows where window !== target && window.isVisible {
            _ = window.makeFirstResponder(nil)
        }
    }

    static func keyWindow(identified identifier: String) -> NSWindow? {
        NSApp.keyWindow?.identifier?.rawValue == identifier ? NSApp.keyWindow : nil
    }

    /// True when the bound field's window is key and a text editor (the shared
    /// field editor, also for secure fields) holds its first responder.
    static func isTextFocus(_ bound: Bool, in window: NSWindow?,
                            keyWindow: NSWindow? = NSApp.keyWindow) -> Bool {
        guard bound, let window, window === keyWindow else { return false }
        return window.firstResponder is NSText
    }
}

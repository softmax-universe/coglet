import AppKit
import SwiftUI

/// Weak handle on the probe view laid out behind one SwiftUI text field. Keep it
/// in `@State`: registry closures may outlive the body that created them.
final class NativeFieldAnchor {
    weak var view: NSView?
}

/// An empty view with the frame of the field it backs.
struct NativeFieldProbe: NSViewRepresentable {
    let anchor: NativeFieldAnchor
    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        anchor.view = view
        return view
    }
    func updateNSView(_ view: NSView, context: Context) { anchor.view = view }
}

/// SwiftUI's focus binding names the field; AppKit confirms the focus is real and
/// is on that field. Neither suffices alone: a binding can move before the first
/// responder does, or stay set in a window that is no longer key. SwiftUI does not
/// put a field's accessibility identifier on its native view, so the field is
/// recognised by where it is.
@MainActor enum NativeControlFocus {
    /// Pass the window about to take focus: with no key window, a default would
    /// also clear that window's responder, which an unchanged binding never restores.
    static func clearOtherWindows(except target: NSWindow?) {
        for window in NSApp.windows where window !== target && window.isVisible {
            _ = window.makeFirstResponder(nil)
        }
    }

    static func window(identified identifier: String) -> NSWindow? {
        NSApp.windows.first { $0.isVisible && $0.identifier?.rawValue == identifier }
    }

    /// This app's on-screen windows, front to back, panels included.
    static func frontToBack() -> [NSWindow] {
        (NSWindow.windowNumbers(options: .allSpaces) ?? []).compactMap {
            NSApp.window(withWindowNumber: $0.intValue)
        }
    }

    /// True when the bound field's window owns text focus and its first responder
    /// is the field editor (also used by secure fields) of the control over
    /// `anchor`. The key window owns focus. An app that is not active has no key
    /// window at all, yet still moves its first responder, so the owner is then
    /// the frontmost window editing text: every window keeps its own first
    /// responder, and only one field may report focus.
    static func isTextFocus(_ bound: Bool, field anchor: NSView?, in window: NSWindow?,
                            keyWindow: NSWindow? = NSApp.keyWindow,
                            ordered: @autoclosure () -> [NSWindow] = frontToBack()) -> Bool {
        guard bound, let window,
              window === (keyWindow ?? ordered().first { $0.firstResponder is NSTextView }),
              let anchor, anchor.window === window,
              let editor = window.firstResponder as? NSTextView,
              let control = editor.delegate as? NSView, control.window === window else { return false }
        let frame = control.convert(control.bounds, to: nil)
        return anchor.convert(anchor.bounds, to: nil).contains(NSPoint(x: frame.midX, y: frame.midY))
    }
}

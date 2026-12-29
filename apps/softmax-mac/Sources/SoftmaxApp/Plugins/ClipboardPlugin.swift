import AppKit
import SoftmaxCore

/// Where `clipboard.write` touches a pasteboard. It only writes.
@MainActor final class PasteboardClipboard: ClipboardWriting {
    private let pasteboard: NSPasteboard
    init(pasteboard: NSPasteboard = .general) { self.pasteboard = pasteboard }

    func write(_ text: String) -> Bool {
        pasteboard.clearContents()
        return pasteboard.setString(text, forType: .string)
    }
}

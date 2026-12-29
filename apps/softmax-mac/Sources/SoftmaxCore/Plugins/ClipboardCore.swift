import Foundation

/// Seam over the pasteboard. The AppKit binding lives only in the app target.
/// It has no way to read, so no tool can.
@MainActor public protocol ClipboardWriting: AnyObject {
    /// Replaces what is on the clipboard. False when macOS did not take the text.
    func write(_ text: String) -> Bool
}

/// The `clipboard.write` agent tool: puts text on this Mac's clipboard. The answer never repeats the text.
@MainActor public final class ClipboardCore {
    public nonisolated static let pluginID = "clipboard"
    public nonisolated static let writeTool = "clipboard.write"
    public nonisolated static let maxTextBytes = 8192
    public nonisolated static let descriptor = PluginDescriptor(
        id: ClipboardCore.pluginID, name: "Clipboard",
        summary: "Copy text to this Mac’s clipboard when you ask. It cannot read what is there.",
        kinds: [.adapter], enabledByDefault: false)
    private let controller: ClipboardWriting
    public init(controller: ClipboardWriting) { self.controller = controller }

    /// Throws before anything is touched, so a refused call keeps what was on the clipboard.
    public func write(_ args: [String: Any]) throws -> [String: Any] {
        guard let text = try AgentToolArguments.strings(args, required: ["text": Self.maxTextBytes])["text"] else {
            throw AgentToolArguments.Failure.invalid
        }
        return controller.write(text) ? ["copied": true] : ["error": "Unavailable"]
    }

    var toolSet: PluginToolSet {
        PluginToolSet(pluginID: Self.pluginID, tools: [
            PluginTool(
                name: Self.writeTool,
                description: "Put text on this Mac's clipboard, replacing what is there, when the person asks to copy something. Give exactly the text to paste, at most 8192 UTF-8 bytes. The clipboard cannot be read.",
                properties: ["text": PluginTool.string(Self.maxTextBytes)], required: ["text"],
                perform: { try self.write($0) })
        ])
    }
}

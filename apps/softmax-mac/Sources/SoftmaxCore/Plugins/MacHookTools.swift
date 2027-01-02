import Foundation

/// One call of a Mac hook tool, its arguments already checked.
public enum MacHookCall: Equatable, Sendable {
    public enum WindowAction: Equatable, Sendable {
        case focus, minimize, close
        /// Global points, from the top left of the main display. Also moves between displays.
        case move(x: Int, y: Int, width: Int?, height: Int?)
    }
    case watchStart(framesPerSecond: Int), watchStop, watchStatus
    case screenDiff(seconds: Int)
    case appsList, windowList, clipboardRead, shortcutsList
    /// `title` has to match the listed one, so that a stale id never closes another window.
    case windowControl(id: String, title: String, action: WindowAction)
    case menus(path: [String], press: Bool, statusItems: Bool)
    case shortcutRun(name: String, input: String?)
    case notify(title: String, body: String)
    case spotlight(query: String)
}

/// The system side. The AppKit binding lives only in the app target.
@MainActor public protocol MacHooking: AnyObject {
    func perform(_ call: MacHookCall) async -> [String: Any]
}

/// The tools behind the Screen Watching, Control, Automation and Clipboard switches.
@MainActor public enum MacHookTools {
    public nonisolated static let toolNames = [
        "screen.watch_start", "screen.watch_stop", "screen.watch_status", "screen.diff",
        "window.list", "window.control", "macos.menus", "macos.shortcuts",
        "clipboard.read", "apps.list", "macos.notify", "macos.spotlight"
    ]

    public static func toolSets(_ hooks: any MacHooking) -> [PluginToolSet] {
        func tool(_ name: String, _ description: String, _ properties: [String: Any] = [:],
                  required: [String] = []) -> PluginTool {
            PluginTool(name: name, description: description, properties: properties, required: required) {
                [weak hooks] args in
                let call = try parse(name, args)
                guard !Task.isCancelled else { return ["error": "Unavailable"] }
                return await hooks?.perform(call) ?? ["error": "Unavailable"]
            }
        }
        func integer(_ min: Int, _ max: Int) -> [String: Any] { ["type": "integer", "minimum": min, "maximum": max] }
        func word(_ values: [String]) -> [String: Any] { ["type": "string", "enum": values] }
        func set(_ capability: ComputerUseCapability, _ tools: [PluginTool]) -> PluginToolSet {
            PluginToolSet(pluginID: capability.pluginID, tools: tools)
        }
        return [
            set(.monitor, [
                tool("screen.watch_start", "Start watching the main display for changes, until screen_watch_stop. Only which areas changed and which window was in front are kept, in memory, for 10 minutes. Nothing is noted while a private window is on screen.",
                     ["frames_per_second": integer(2, 5)]),
                tool("screen.watch_stop", "Stop watching the screen and forget what was noted."),
                tool("screen.watch_status", "Whether the screen is being watched."),
                tool("screen.diff", "What changed on the screen while it was watched: time, window and area in percent of the display. Use screen_capture to see it.",
                     ["seconds": integer(1, 600)])
            ]),
            set(.control, [
                tool("window.list", "List the windows of running apps with their id, title and frame."),
                tool("window.control", "Focus, minimize, close or move one window from window_list. Give its id and title exactly as listed. move takes x and y, and optionally width and height, in screen points; use it to move between displays.",
                     ["id": PluginTool.string(32), "title": PluginTool.string(512),
                      "action": word(["focus", "minimize", "close", "move"]),
                      "x": integer(-20000, 20000), "y": integer(-20000, 20000),
                      "width": integer(100, 20000), "height": integer(100, 20000)],
                     required: ["id", "title", "action"]),
                tool("macos.menus", "Read or click the menu bar of the app in front, or with status_items its items at the right of the menu bar. path is the chain of titles, empty for the top level. press clicks the last one.",
                     ["path": ["type": "array", "items": PluginTool.string(200), "maxItems": 4] as [String: Any],
                      "press": ["type": "boolean"], "status_items": ["type": "boolean"]])
            ]),
            set(.automation, [
                tool("macos.shortcuts", "List Apple Shortcuts, or run one. Only Shortcuts the person has allowed can be run.",
                     ["action": word(["list", "run"]), "name": PluginTool.string(256), "input": PluginTool.string(8192)],
                     required: ["action"])
            ]),
            set(.clipboard, [
                tool("clipboard.read", "Read the text on this Mac's clipboard, when the request is about what the person copied."),
                tool("apps.list", "List the running apps and which one is in front."),
                tool("macos.notify", "Show a macOS notification.",
                     ["title": PluginTool.string(200), "body": PluginTool.string(1000)], required: ["title"]),
                tool("macos.spotlight", "Search this Mac's Spotlight index in the home folder, by words or a metadata query such as kMDItemContentType == 'com.adobe.pdf'. Returns paths.",
                     ["query": PluginTool.string(200)], required: ["query"])
            ])
        ]
    }
}

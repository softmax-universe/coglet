import Foundation

/// What a computer-use model may do on this Mac, one master switch each. Every switch is off until the
/// person turns it on in Settings; no tool and no guest can turn one.
public enum ComputerUseCapability: String, CaseIterable, Sendable {
    case screen, monitor, control, shell, files, automation, clipboard

    public var pluginID: String { "computer.\(rawValue)" }

    public static func isSwitch(_ pluginID: String) -> Bool { allCases.contains { $0.pluginID == pluginID } }

    /// False while this version has no tool behind the switch. Such a switch stays locked, so that no
    /// consent is stored for something a later version adds.
    public var isAvailable: Bool { self != .shell && self != .files }

    public var title: String {
        switch self {
        case .screen: "Screenshots"
        case .monitor: "Screen Watching"
        case .control: "Windows & Menus"
        case .shell: "Shell & Terminal"
        case .files: "Files"
        case .automation: "Shortcuts"
        case .clipboard: "Clipboard Read & OS Hooks"
        }
    }

    public var summary: String {
        switch self {
        case .screen: "Let Softmax take screenshots when a request needs them. Softmax’s own windows, password managers and windows marked private are left out. Needs Screen Recording."
        case .monitor: "Let Softmax watch the screen for changes when asked. It keeps which areas changed and which window was in front, in memory only. Needs Screen Recording."
        case .control: "List, focus, move and close windows, and read and click menus. Needs Accessibility."
        case .shell: "Run commands in Terminal shells."
        case .files: "Read and change files. Protected folders need Full Disk Access."
        case .automation: "List your Apple Shortcuts and run those on your allowed list."
        case .clipboard: "Read the clipboard, list running apps, search Spotlight and show notifications. What is read goes to the model."
        }
    }

    public var descriptor: PluginDescriptor {
        PluginDescriptor(id: pluginID, name: title, summary: summary, kinds: [.surface], enabledByDefault: false)
    }
}

/// One `screen.capture` call, already checked.
public struct ScreenShotRequest: Equatable, Sendable {
    public enum Scope: Equatable, Sendable {
        case activeDisplay, activeWindow, cursorDisplay
        case window(UInt32)
    }
    public static let defaultMaxEdge = 1536
    public let scope: Scope
    public let maxEdge: Int

    /// Closed arguments: `scope` (default `active_display`), `window_id` with `window` only, `max_edge_px`.
    public init(arguments: [String: Any]) throws {
        guard arguments.keys.allSatisfy({ ["scope", "window_id", "max_edge_px"].contains($0) }) else {
            throw AgentToolArguments.Failure.invalid
        }
        func integer(_ key: String, _ range: ClosedRange<Int>) throws -> Int? {
            guard let raw = arguments[key] else { return nil }
            guard let number = raw as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(),
                  number.doubleValue == number.doubleValue.rounded(),
                  number.doubleValue >= Double(range.lowerBound), number.doubleValue <= Double(range.upperBound) else {
                throw AgentToolArguments.Failure.invalid
            }
            return number.intValue
        }
        let window = try integer("window_id", 1...Int(UInt32.max))
        let name: String
        if let raw = arguments["scope"] {
            guard let text = raw as? String else { throw AgentToolArguments.Failure.invalid }
            name = text
        } else { name = "active_display" }
        switch (name, window) {
        case ("active_display", nil): scope = .activeDisplay
        case ("active_window", nil): scope = .activeWindow
        case ("cursor_display", nil): scope = .cursorDisplay
        case ("window", let id?): scope = .window(UInt32(id))
        default: throw AgentToolArguments.Failure.invalid
        }
        maxEdge = try integer("max_edge_px", 512...2560) ?? Self.defaultMaxEdge
    }
}

/// Takes the picture. The answer is `{data, width, height, display_id, app, window_title}` or `{error}`.
@MainActor public protocol ScreenShooting: AnyObject {
    func shoot(_ request: ScreenShotRequest) async -> [String: Any]
}

/// The `screen.capture` agent tool, offered only while the Screenshots switch is on.
@MainActor public enum ScreenCaptureCore {
    public nonisolated static let toolName = "screen.capture"

    public static func toolSet(shooter: any ScreenShooting) -> PluginToolSet {
        PluginToolSet(pluginID: ComputerUseCapability.screen.pluginID, tools: [
            PluginTool(name: toolName,
                description: "Take a screenshot of this Mac and look at it. scope is active_display (default), active_window, cursor_display, or window with window_id. max_edge_px limits the longer side.",
                properties: [
                    "scope": ["type": "string", "enum": ["active_display", "active_window", "cursor_display", "window"]],
                    "window_id": ["type": "integer", "minimum": 1],
                    "max_edge_px": ["type": "integer", "minimum": 512, "maximum": 2560]
                ]) { [weak shooter] args in
                    let request = try ScreenShotRequest(arguments: args)
                    return await shooter?.shoot(request) ?? ["error": "Unavailable"]
                }
        ])
    }
}

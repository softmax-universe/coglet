import Foundation

/// The closed set of places a window can be put. There are no coordinates to choose.
public enum WindowPlacement: String, CaseIterable, Sendable {
    case left, right, top, bottom, fill, centre

    /// Where a window belongs inside a screen's visible area. All rectangles have their origin at the
    /// top left of the main screen with y growing downwards, as the Accessibility API has them.
    /// `centre` keeps the window's size; a window that cannot be resized may stay larger than the area.
    public func frame(window: CGRect, visible: CGRect, resizable: Bool) -> CGRect {
        let halfWidth = (visible.width / 2).rounded(.down), halfHeight = (visible.height / 2).rounded(.down)
        let x = visible.minX, y = visible.minY, width = visible.width, height = visible.height
        switch self {
        case .left: return CGRect(x: x, y: y, width: halfWidth, height: height)
        case .right: return CGRect(x: x + halfWidth, y: y, width: width - halfWidth, height: height)
        case .top: return CGRect(x: x, y: y, width: width, height: halfHeight)
        case .bottom: return CGRect(x: x, y: y + halfHeight, width: width, height: height - halfHeight)
        case .fill: return visible
        case .centre:
            let size = resizable
                ? CGSize(width: min(window.width, width), height: min(window.height, height)) : window.size
            // A window too large for the screen keeps its title bar and left edge in reach.
            return CGRect(x: max(x, (visible.midX - size.width / 2).rounded()),
                          y: max(y, (visible.midY - size.height / 2).rounded()),
                          width: size.width, height: size.height)
        }
    }
}

/// One screen: all of it, and the part that the menu bar and Dock leave free.
public struct ScreenArea: Equatable, Sendable {
    public let frame: CGRect
    public let visible: CGRect
    public init(frame: CGRect, visible: CGRect) { self.frame = frame; self.visible = visible }

    /// AppKit measures upwards from the main screen's bottom left; Accessibility downwards from its top left.
    public static func fromAppKit(frame: CGRect, visible: CGRect, mainHeight: CGFloat) -> ScreenArea {
        func flip(_ rect: CGRect) -> CGRect {
            CGRect(x: rect.minX, y: mainHeight - rect.maxY, width: rect.width, height: rect.height)
        }
        return ScreenArea(frame: flip(frame), visible: flip(visible))
    }

    /// The screen that shows most of the window, or the main (first) one when none shows any of it.
    public static func holding(_ window: CGRect, among screens: [ScreenArea]) -> ScreenArea? {
        func shown(_ screen: ScreenArea) -> CGFloat {
            let part = screen.frame.intersection(window)
            return part.isNull ? 0 : part.width * part.height
        }
        guard let best = screens.max(by: { shown($0) < shown($1) }), shown(best) > 0 else { return screens.first }
        return best
    }
}

/// One window as it was found. It is moved through the same handle, never looked up again by name.
@MainActor public protocol ArrangeableWindow: AnyObject {
    var appName: String { get }
    var belongsToSoftmax: Bool { get }
    var isFullScreen: Bool { get }
    var isMovable: Bool { get }
    var isResizable: Bool { get }
    var frame: CGRect { get }
    /// Asks the app for this frame, and returns the one the window has afterwards. Nil if unreadable.
    func move(to target: CGRect, resize: Bool) -> CGRect?
}

public enum FrontWindowLookup {
    case window(any ArrangeableWindow)
    case noAccessibility
    case noWindow
    case noAnswer
}

/// Seam over the system. The Accessibility binding lives only in the app target.
@MainActor public protocol WindowArranging: AnyObject {
    /// The focused window of the frontmost app that is not Softmax.
    func frontWindow() -> FrontWindowLookup
    func screens() -> [ScreenArea]
}

/// The `window.arrange` agent tool.
@MainActor public final class WindowArrangeCore {
    public nonisolated static let pluginID = "window-arrange"
    public nonisolated static let arrangeTool = "window.arrange"
    public nonisolated static let descriptor = PluginDescriptor(
        id: WindowArrangeCore.pluginID, name: "Windows",
        summary: "Move the front window of another app to a half of its screen, fill the screen with it or centre it. Uses Accessibility access.",
        kinds: [.adapter], enabledByDefault: false)
    private let controller: WindowArranging
    public init(controller: WindowArranging) { self.controller = controller }

    /// The process to act on: the frontmost one, or the nearest one behind it when that is Softmax.
    public nonisolated static func target(front: Int32?, behind: [Int32], isSoftmax: (Int32) -> Bool) -> Int32? {
        ([front].compactMap { $0 } + behind).first { !isSoftmax($0) }
    }

    public nonisolated static func request(_ args: [String: Any]) throws -> WindowPlacement {
        guard Set(args.keys) == ["placement"], let word = args["placement"] as? String,
              let placement = WindowPlacement(rawValue: word) else { throw AgentToolArguments.Failure.invalid }
        return placement
    }

    public func arrange(_ args: [String: Any]) throws -> [String: Any] {
        let placement = try Self.request(args)
        guard !Task.isCancelled else { return ["error": "Unavailable"] }
        let window: any ArrangeableWindow
        switch controller.frontWindow() {
        case .window(let found): window = found
        case .noAccessibility:
            return Self.refusal("NoAccessibility", "Softmax does not have Accessibility access, which moving windows needs. The person can allow it in Softmax Settings, under Permissions.")
        case .noWindow: return Self.refusal("NoWindow", "The app in front has no window to move.")
        case .noAnswer: return Self.refusal("NoAnswer", "The app in front did not answer.")
        }
        if window.belongsToSoftmax { return Self.refusal("Denied", "Softmax's own windows are not moved.") }
        if window.isFullScreen { return Self.refusal("FullScreen", "The window is full screen. The person has to leave full screen first.") }
        if !window.isMovable { return Self.refusal("NotMovable", "This window cannot be moved.") }
        if placement != .centre && !window.isResizable {
            return Self.refusal("NotResizable", "This window cannot be resized. It can only be centred.")
        }
        let before = window.frame
        guard let screen = ScreenArea.holding(before, among: controller.screens()) else { return ["error": "Unavailable"] }
        let target = placement.frame(window: before, visible: screen.visible, resizable: window.isResizable)
        guard let after = window.move(to: target, resize: target.size != before.size) else {
            return ["error": "NoAnswer", "note": "The app stopped answering, so it is unknown where the window is now."]
        }
        if Self.close(after, target) { return ["arranged": placement.rawValue, "app": window.appName] }
        if Self.close(after, before) { return Self.refusal("NotMoved", "The app did not let the window move.") }
        return ["error": "NotExact", "app": window.appName,
                "note": "The window changed, but the app kept its own limits, so it is not exactly where it was asked to be."]
    }

    private nonisolated static func refusal(_ error: String, _ why: String) -> [String: Any] {
        ["error": error, "note": why + " Nothing was moved."]
    }

    private nonisolated static func close(_ one: CGRect, _ other: CGRect) -> Bool {
        abs(one.minX - other.minX) <= 2 && abs(one.minY - other.minY) <= 2
            && abs(one.width - other.width) <= 2 && abs(one.height - other.height) <= 2
    }

    var toolSet: PluginToolSet {
        PluginToolSet(pluginID: Self.pluginID, tools: [PluginTool(
            name: Self.arrangeTool,
            description: "Move the focused window of the app in front (never Softmax): to the left, right, top or bottom half of its screen, to fill the screen's usable area (not full screen mode), or to its centre at the same size. It cannot choose another app or window.",
            properties: ["placement": ["type": "string", "enum": WindowPlacement.allCases.map(\.rawValue)] as [String: Any]],
            required: ["placement"],
            perform: { try self.arrange($0) })])
    }
}

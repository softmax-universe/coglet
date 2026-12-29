import AppKit
import ApplicationServices
import SoftmaxCore

/// Finds and moves one window through Accessibility. It never asks for the permission itself,
/// sends no keystrokes and runs no scripts.
@MainActor final class AXWindowArranger: WindowArranging {
    /// Each message to another app is bounded, so that a hung one cannot hang Softmax.
    static let timeout: Float = 0.5

    func screens() -> [ScreenArea] {
        let mainHeight = NSScreen.screens.first?.frame.height ?? 0
        return NSScreen.screens.map {
            ScreenArea.fromAppKit(frame: $0.frame, visible: $0.visibleFrame, mainHeight: mainHeight)
        }
    }

    func frontWindow() -> FrontWindowLookup {
        guard AXIsProcessTrusted() else { return .noAccessibility }
        let front = NSWorkspace.shared.frontmostApplication?.processIdentifier
        guard let pid = WindowArrangeCore.target(front: front, behind: windowOwners(), isSoftmax: isSoftmax),
              let app = NSRunningApplication(processIdentifier: pid) else { return .noWindow }
        let element = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(element, Self.timeout)
        var value: CFTypeRef?
        var status = AXUIElementCopyAttributeValue(element, kAXFocusedWindowAttribute as CFString, &value)
        // An app behind Softmax may name only its main window.
        if status == .noValue {
            status = AXUIElementCopyAttributeValue(element, kAXMainWindowAttribute as CFString, &value)
        }
        if status == .apiDisabled { return .noAccessibility }
        if status == .cannotComplete { return .noAnswer }
        guard status == .success, let value, CFGetTypeID(value) == AXUIElementGetTypeID() else { return .noWindow }
        let window = unsafeDowncast(value, to: AXUIElement.self)
        AXUIElementSetMessagingTimeout(window, Self.timeout)
        guard let frame = AXArrangeableWindow.frame(of: window) else { return .noAnswer }
        return .window(AXArrangeableWindow(window, appName: app.localizedName ?? "the app in front",
                                           belongsToSoftmax: isSoftmax(pid), frame: frame))
    }

    /// Regular apps with an ordinary window on screen, front to back. Needs no Screen Recording access.
    private func windowOwners() -> [Int32] {
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
        return windows.compactMap { window in
            guard (window[kCGWindowLayer as String] as? Int) == 0,
                  let pid = window[kCGWindowOwnerPID as String] as? Int32,
                  NSRunningApplication(processIdentifier: pid)?.activationPolicy == .regular else { return nil }
            return pid
        }
    }

    private func isSoftmax(_ pid: Int32) -> Bool {
        if pid == ProcessInfo.processInfo.processIdentifier { return true }
        guard let id = NSRunningApplication(processIdentifier: pid)?.bundleIdentifier else { return false }
        return id == Bundle.main.bundleIdentifier || ["com.softmax.app", "com.softmax.app.proof"].contains(id)
    }
}

@MainActor private final class AXArrangeableWindow: ArrangeableWindow {
    private let element: AXUIElement
    let appName: String
    let belongsToSoftmax: Bool
    let frame: CGRect

    init(_ element: AXUIElement, appName: String, belongsToSoftmax: Bool, frame: CGRect) {
        self.element = element; self.appName = appName
        self.belongsToSoftmax = belongsToSoftmax; self.frame = frame
    }

    var isFullScreen: Bool {
        var value: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, "AXFullScreen" as CFString, &value) == .success else { return false }
        return value as? Bool ?? false
    }
    var isMovable: Bool { settable(kAXPositionAttribute) }
    var isResizable: Bool { settable(kAXSizeAttribute) }

    private func settable(_ attribute: String) -> Bool {
        var answer = DarwinBoolean(false)
        return AXUIElementIsAttributeSettable(element, attribute as CFString, &answer) == .success && answer.boolValue
    }

    func move(to target: CGRect, resize: Bool) -> CGRect? {
        // Size first and again after the move: an app may limit a size by where the window is.
        if resize { set(target.size) }
        var origin = target.origin
        if let value = AXValueCreate(.cgPoint, &origin) {
            AXUIElementSetAttributeValue(element, kAXPositionAttribute as CFString, value)
        }
        if resize { set(target.size) }
        return Self.frame(of: element)
    }

    private func set(_ size: CGSize) {
        var size = size
        if let value = AXValueCreate(.cgSize, &size) {
            AXUIElementSetAttributeValue(element, kAXSizeAttribute as CFString, value)
        }
    }

    static func frame(of window: AXUIElement) -> CGRect? {
        var position: CFTypeRef?
        var extent: CFTypeRef?
        guard AXUIElementCopyAttributeValue(window, kAXPositionAttribute as CFString, &position) == .success,
              AXUIElementCopyAttributeValue(window, kAXSizeAttribute as CFString, &extent) == .success,
              let position, CFGetTypeID(position) == AXValueGetTypeID(),
              let extent, CFGetTypeID(extent) == AXValueGetTypeID() else { return nil }
        var origin = CGPoint.zero
        var size = CGSize.zero
        guard AXValueGetValue(unsafeDowncast(position, to: AXValue.self), .cgPoint, &origin),
              AXValueGetValue(unsafeDowncast(extent, to: AXValue.self), .cgSize, &size) else { return nil }
        return CGRect(origin: origin, size: size)
    }
}

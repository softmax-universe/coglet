import AppKit
import ApplicationServices
import SoftmaxCore

/// Small Accessibility readers. Every message to another app is bounded in time.
@MainActor enum AXRead {
    static func application(_ pid: pid_t) -> AXUIElement {
        let element = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(element, 0.5)
        return element
    }
    static func value(_ element: AXUIElement, _ attribute: String) -> CFTypeRef? {
        var value: CFTypeRef?
        return AXUIElementCopyAttributeValue(element, attribute as CFString, &value) == .success ? value : nil
    }
    static func element(_ element: AXUIElement, _ attribute: String) -> AXUIElement? {
        guard let raw = value(element, attribute), CFGetTypeID(raw) == AXUIElementGetTypeID() else { return nil }
        return unsafeDowncast(raw, to: AXUIElement.self)
    }
    static func elements(_ element: AXUIElement, _ attribute: String) -> [AXUIElement] {
        value(element, attribute) as? [AXUIElement] ?? []
    }
    static func title(_ element: AXUIElement) -> String { String(fullTitle(element).prefix(120)) }
    static func fullTitle(_ element: AXUIElement) -> String {
        let text = value(element, kAXTitleAttribute) as? String ?? ""
        return text.isEmpty ? value(element, kAXDescriptionAttribute) as? String ?? "" : text
    }
    /// The one privacy check for a window. The whole title: its private marker is often at the end.
    static func isPrivate(_ window: AXUIElement, of app: NSRunningApplication) -> Bool {
        PrivateWindowPolicy.default.isPrivate(bundleID: app.bundleIdentifier ?? "", windowTitle: fullTitle(window))
    }
    static var denied: [String: Any] {
        ["error": "NoAccessibility", "note": "Softmax does not have Accessibility access. The person can allow it in Softmax Settings, under Permissions."]
    }
}

/// `window.list` and `window.control`. An id stands for the Accessibility element that was listed.
@MainActor enum MacWindows {
    static func list(_ listed: inout ListedWindows<AXUIElement>) -> [String: Any] {
        guard AXIsProcessTrusted() else { return AXRead.denied }
        var rows: [[String: Any]] = []
        var shown: [AXUIElement] = []
        for app in SystemMacHooks.runningApps() {
            let windows = AXRead.elements(AXRead.application(app.processIdentifier), kAXWindowsAttribute)
            for window in windows.prefix(16) where rows.count < 60 {
                if AXRead.isPrivate(window, of: app) { continue }
                let title = AXRead.title(window)
                var row: [String: Any] = ["app": app.localizedName ?? "", "title": title,
                                          "minimized": AXRead.value(window, kAXMinimizedAttribute) as? Bool ?? false]
                if let frame = frame(window) {
                    row["frame"] = ["x": Int(frame.minX), "y": Int(frame.minY),
                                    "width": Int(frame.width), "height": Int(frame.height)]
                }
                rows.append(row)
                shown.append(window)
            }
        }
        for (index, id) in listed.list(shown).enumerated() { rows[index]["id"] = id }
        return ["windows": rows]
    }

    static func control(id: String, title: String, action: MacHookCall.WindowAction,
                        _ listed: ListedWindows<AXUIElement>) -> [String: Any] {
        guard AXIsProcessTrusted() else { return AXRead.denied }
        let changed: [String: Any] = ["error": "NotFound", "note": "The windows have changed. Call window_list again."]
        var pid: pid_t = 0
        guard let window = listed.window(id), AXUIElementGetPid(window, &pid) == .success,
              let app = NSRunningApplication(processIdentifier: pid), SystemMacHooks.isOpen(app),
              AXRead.elements(AXRead.application(pid), kAXWindowsAttribute).contains(window),
              AXRead.title(window) == title,
              !AXRead.isPrivate(window, of: app) else {
            return changed
        }
        AXUIElementSetMessagingTimeout(window, 0.5)
        let done: Bool
        switch action {
        case .focus:
            AXUIElementSetAttributeValue(window, kAXMinimizedAttribute as CFString, kCFBooleanFalse)
            done = AXUIElementPerformAction(window, kAXRaiseAction as CFString) == .success && app.activate()
        case .minimize:
            done = AXUIElementSetAttributeValue(window, kAXMinimizedAttribute as CFString, kCFBooleanTrue) == .success
        case .close:
            // The close button, so that the app still asks about unsaved work.
            done = AXRead.element(window, kAXCloseButtonAttribute)
                .map { AXUIElementPerformAction($0, kAXPressAction as CFString) == .success } ?? false
        case .move(let x, let y, let width, let height):
            var origin = CGPoint(x: x, y: y)
            var moved = false
            if let value = AXValueCreate(.cgPoint, &origin) {
                moved = AXUIElementSetAttributeValue(window, kAXPositionAttribute as CFString, value) == .success
            }
            if let width, let height {
                var size = CGSize(width: width, height: height)
                if let value = AXValueCreate(.cgSize, &size) {
                    moved = AXUIElementSetAttributeValue(window, kAXSizeAttribute as CFString, value) == .success && moved
                }
            }
            done = moved
        }
        return done ? ["done": true] : ["error": "Refused", "note": "The app did not allow it."]
    }

    private static func frame(_ window: AXUIElement) -> CGRect? {
        guard let position = AXRead.value(window, kAXPositionAttribute), CFGetTypeID(position) == AXValueGetTypeID(),
              let extent = AXRead.value(window, kAXSizeAttribute), CFGetTypeID(extent) == AXValueGetTypeID() else { return nil }
        var origin = CGPoint.zero, size = CGSize.zero
        guard AXValueGetValue(unsafeDowncast(position, to: AXValue.self), .cgPoint, &origin),
              AXValueGetValue(unsafeDowncast(extent, to: AXValue.self), .cgSize, &size) else { return nil }
        return CGRect(origin: origin, size: size)
    }
}

/// `macos.menus`: the menu bar, or the status items, of the app in front.
@MainActor enum MacMenus {
    static func holdsPrivateWindow(_ titles: [String], bundleID: String) -> Bool {
        titles.contains { PrivateWindowPolicy.default.isPrivate(bundleID: bundleID, windowTitle: $0) }
    }

    /// Nil when the app does not tell. The window server also knows windows on other Spaces,
    /// and names them when Softmax has Screen Recording.
    private static func windowTitles(_ app: NSRunningApplication) -> [String]? {
        let element = AXRead.application(app.processIdentifier)
        guard let windows = AXRead.value(element, kAXWindowsAttribute) as? [AXUIElement] else { return nil }
        let server = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as? [[String: Any]] ?? []
        return windows.map { AXRead.fullTitle($0) } + server.compactMap {
            ($0[kCGWindowOwnerPID as String] as? pid_t) == app.processIdentifier
                ? $0[kCGWindowName as String] as? String : nil
        }
    }

    static func perform(path: [String], press: Bool, statusItems: Bool) -> [String: Any] {
        guard AXIsProcessTrusted() else { return AXRead.denied }
        guard let app = NSWorkspace.shared.frontmostApplication, SystemMacHooks.isOpen(app),
              let bar = AXRead.element(AXRead.application(app.processIdentifier),
                                       statusItems ? "AXExtrasMenuBar" : kAXMenuBarAttribute) else {
            return ["error": "NotFound", "note": "There is no such menu bar to read."]
        }
        // Menus name the app's windows and pages, also those behind the front one.
        guard let titles = windowTitles(app), !holdsPrivateWindow(titles, bundleID: app.bundleIdentifier ?? "") else {
            return ["error": "Private", "note": "This app has a private window open, or its windows could not be checked, so its menus are left alone."]
        }
        var items = AXRead.elements(bar, kAXChildrenAttribute)
        var found: AXUIElement?
        for name in path {
            guard let item = items.first(where: { AXRead.title($0) == name }) else { return ["error": "NotFound"] }
            found = item
            // An item holds one menu, which holds the next items.
            items = AXRead.elements(item, kAXChildrenAttribute).flatMap { AXRead.elements($0, kAXChildrenAttribute) }
        }
        if press, let found {
            guard AXRead.value(found, kAXEnabledAttribute) as? Bool != false,
                  AXUIElementPerformAction(found, kAXPressAction as CFString) == .success else {
                return ["error": "Refused"]
            }
            return ["pressed": path]
        }
        return ["app": app.localizedName ?? "",
                "items": items.map { AXRead.title($0) }.filter { !$0.isEmpty }.prefix(80).map { $0 }]
    }
}

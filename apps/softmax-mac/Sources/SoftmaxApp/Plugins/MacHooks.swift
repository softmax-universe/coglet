import AppKit
import ApplicationServices
import SoftmaxCore
@preconcurrency import UserNotifications

/// The system side of `MacHookTools`. Password managers are left out of what it lists and touches.
@MainActor final class SystemMacHooks: MacHooking {
    let monitor = ScreenMonitorService()
    private var listed = ListedWindows<AXUIElement>()

    func perform(_ call: MacHookCall) async -> [String: Any] {
        switch call {
        case .watchStart(let rate):
            guard await monitor.start(framesPerSecond: rate) else {
                return ["error": "Unavailable", "note": "Screen watching needs Screen Recording. The person can allow it in System Settings."]
            }
            return ["active": true, "frames_per_second": monitor.rate]
        case .watchStop:
            monitor.stop()
            return ["active": false]
        case .watchStatus:
            var status: [String: Any] = ["active": monitor.rate > 0, "frames_per_second": monitor.rate]
            if let seconds = monitor.latest()?.secondsAgo { status["seconds_ago"] = seconds }
            return status
        case .screenDiff(let seconds):
            guard monitor.rate > 0 else { return ["error": "NotWatching", "note": "Call screen_watch_start first."] }
            let now = ScreenMonitorService.now()
            return ["changes": monitor.changes(seconds: TimeInterval(seconds)).suffix(40).map { change -> [String: Any] in
                var row: [String: Any] = ["seconds_ago": max(0, Int(now - change.at)),
                                          "app": change.app, "window": change.title]
                if !change.tiles.isEmpty {
                    let box = change.box
                    row["area_percent"] = ["x": box.x, "y": box.y, "width": box.width, "height": box.height]
                }
                return row
            }]
        case .appsList:
            let front = NSWorkspace.shared.frontmostApplication?.processIdentifier
            return ["apps": Self.runningApps().prefix(64).map { app -> [String: Any] in
                ["name": app.localizedName ?? "", "bundle_id": app.bundleIdentifier ?? "",
                 "in_front": app.processIdentifier == front, "hidden": app.isHidden]
            }]
        case .windowList: return MacWindows.list(&listed)
        case .windowControl(let id, let title, let action): return MacWindows.control(id: id, title: title, action: action, listed)
        case .menus(let path, let press, let status): return MacMenus.perform(path: path, press: press, statusItems: status)
        case .clipboardRead: return Self.readClipboard(.general)
        case .shortcutsList: return await MacCommands.listShortcuts()
        case .shortcutRun(let name, let input): return await MacCommands.runShortcut(name, input: input)
        case .spotlight(let query): return await MacCommands.spotlight(query)
        case .notify(let title, let body): return await Self.notify(title: title, body: body)
        }
    }

    /// Regular apps other than Softmax and password managers.
    static func runningApps() -> [NSRunningApplication] {
        NSWorkspace.shared.runningApplications.filter {
            $0.activationPolicy == .regular && isOpen($0)
        }
    }

    static func isOpen(_ app: NSRunningApplication) -> Bool {
        let id = app.bundleIdentifier ?? ""
        return app.processIdentifier != ProcessInfo.processInfo.processIdentifier
            && id != Bundle.main.bundleIdentifier
            && !PrivateWindowPolicy.default.isPrivate(bundleID: id, windowTitle: "")
    }

    /// Text that an app marked as a secret or as passing through is never read.
    static func readClipboard(_ pasteboard: NSPasteboard) -> [String: Any] {
        let marked = ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType",
                      "com.agilebits.onepassword"]
        if pasteboard.types?.contains(where: { marked.contains($0.rawValue) }) == true {
            return ["error": "Private", "note": "The clipboard holds something marked as a secret."]
        }
        guard let text = pasteboard.string(forType: .string), !text.isEmpty else { return ["error": "NoText"] }
        var kept = text.prefix(8192)
        while kept.utf8.count > 8192 { kept = kept.dropLast(max(1, (kept.utf8.count - 8192) / 4)) }
        return ["text": String(kept), "truncated": kept.count < text.count]
    }

    private static func notify(title: String, body: String) async -> [String: Any] {
        let center = UNUserNotificationCenter.current()
        let allowed = (try? await center.requestAuthorization(options: [.alert, .sound])) == true
        // The person may have switched this off while macOS was asking them.
        guard !Task.isCancelled else { return ["error": "Unavailable"] }
        guard allowed else {
            return ["error": "Denied", "note": "Notifications for Softmax are off in System Settings."]
        }
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        do {
            try await center.add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil))
            return ["notified": true]
        } catch { return ["error": "Unavailable"] }
    }
}

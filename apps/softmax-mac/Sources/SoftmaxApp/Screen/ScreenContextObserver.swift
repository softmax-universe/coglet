import AppKit
import CoreGraphics
import Foundation

/// The person's recent clicks outside Softmax: which app and when, never what was clicked.
/// Few, short-lived and only in memory (ADR-0063).
public struct ScreenContextClicks: Sendable {
    public struct Click: Sendable, Equatable {
        public let at: Date
        public let bundleID: String
        public let app: String
    }
    public static let kept = 20
    public static let keptFor: TimeInterval = 600
    public static let shownFor: TimeInterval = 300
    private var clicks: [Click] = []
    public init() {}

    public mutating func add(bundleID: String, app: String, at: Date) {
        clicks.append(Click(at: at, bundleID: bundleID, app: app))
        clicks = Array(clicks.suffix(Self.kept))
    }
    public mutating func recent(now: Date) -> [Click] {
        clicks.removeAll { now.timeIntervalSince($0.at) >= Self.keptFor }
        return clicks.filter { now.timeIntervalSince($0.at) < Self.shownFor }
    }
    public mutating func clear() { clicks = [] }
}

/// What the person has in front of them, for the paired router (ADR-0063). Workspace
/// notifications and mouse events outside Softmax need no macOS permission, and nothing here
/// reads a window's title or content. Password managers are left out.
@MainActor
public final class ScreenContextObserver {
    public struct App: Sendable, Equatable {
        public let bundleID: String
        public let name: String
        public init(bundleID: String, name: String) { self.bundleID = bundleID; self.name = name }
    }
    private let ownPID = ProcessInfo.processInfo.processIdentifier
    private var activation: NSObjectProtocol?
    private var mouseMonitor: Any?
    private var front: App?
    private var mouse: (point: CGPoint, at: Date)?
    private var clicks = ScreenContextClicks()
    public init() {}

    public var isRunning: Bool { activation != nil }

    public func start() {
        guard activation == nil else { return }
        activation = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didActivateApplicationNotification, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor in self?.noteFront() }
            }
        noteFront()
        // A global monitor sees only events meant for other apps, so using Softmax's own
        // panel to ask does not count as pointing at something.
        mouseMonitor = NSEvent.addGlobalMonitorForEvents(matching: [.mouseMoved, .leftMouseDragged, .leftMouseDown, .rightMouseDown]) { [weak self] event in
            let clicked = event.type == .leftMouseDown || event.type == .rightMouseDown
            let location = NSEvent.mouseLocation
            Task { @MainActor in self?.noteMouse(location, clicked: clicked) }
        }
    }

    /// Forgets everything as well.
    public func stop() {
        if let activation { NSWorkspace.shared.notificationCenter.removeObserver(activation) }
        if let mouseMonitor { NSEvent.removeMonitor(mouseMonitor) }
        activation = nil; mouseMonitor = nil
        front = nil; mouse = nil; clicks.clear()
    }

    /// The app part of `context.now`. `browser` is what the connected browser said, and
    /// `browserBundleID` names that browser, whose clicks the extension describes better.
    public func facts(browser: [String: Any]?, browserBundleID: String?, now: Date = Date()) -> [String: Any] {
        guard isRunning else { return [:] }
        noteFront()
        let under = mouse.flatMap { spot in Self.app(at: spot.point, excluding: ownPID).map { (app: $0, at: spot.at) } }
        return Self.facts(front: front, mouse: under, clicks: clicks.recent(now: now),
                          browser: browser, browserBundleID: browserBundleID, now: now)
    }

    public nonisolated static func facts(front: App?, mouse: (app: App, at: Date)?, clicks: [ScreenContextClicks.Click],
                                         browser: [String: Any]?, browserBundleID: String?, now: Date) -> [String: Any] {
        func ago(_ date: Date) -> Int { max(0, Int(now.timeIntervalSince(date))) }
        func shown(_ bundleID: String) -> Bool { !PrivateWindowPolicy.default.isPrivate(bundleID: bundleID, windowTitle: "") }
        var result: [String: Any] = [:]
        if let front, shown(front.bundleID) { result["app_in_front"] = front.name }
        if let mouse, shown(mouse.app.bundleID) { result["mouse"] = ["app": mouse.app.name, "seconds_ago": ago(mouse.at)] as [String: Any] }
        var rows: [[String: Any]] = clicks
            .filter { shown($0.bundleID) && !(browser != nil && $0.bundleID == browserBundleID) }
            .map { ["seconds_ago": ago($0.at), "app": $0.app] }
        if var browser {
            rows += browser.removeValue(forKey: "clicks") as? [[String: Any]] ?? []
            // Behind another app, the page is not what the person is looking at.
            if let front, front.bundleID == browserBundleID { browser["in_front"] = true } else { browser.removeValue(forKey: "page") }
            result["chrome"] = browser
        }
        if !rows.isEmpty { result["clicks"] = rows }
        return result
    }

    private func noteFront() {
        guard isRunning, let app = NSWorkspace.shared.frontmostApplication, app.processIdentifier != ownPID else { return }
        front = Self.app(app)
    }
    private func noteMouse(_ location: CGPoint, clicked: Bool) {
        guard isRunning, let primary = NSScreen.screens.first else { return }
        // AppKit counts from the bottom of the primary display, window bounds from its top.
        let point = CGPoint(x: location.x, y: primary.frame.maxY - location.y)
        mouse = (point, Date())
        guard clicked, let app = Self.app(at: point, excluding: ownPID) else { return }
        clicks.add(bundleID: app.bundleID, app: app.name, at: Date())
    }
    private static func app(_ app: NSRunningApplication) -> App? {
        guard let name = app.localizedName, !name.isEmpty else { return nil }
        return App(bundleID: app.bundleIdentifier ?? "", name: String(name.prefix(64)))
    }
    private static func app(at point: CGPoint, excluding own: pid_t) -> App? {
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        var display = CGMainDisplayID(), count: UInt32 = 0
        CGGetDisplaysWithPoint(point, 1, &display, &count)
        return owner(at: point, in: windows, display: CGDisplayBounds(display), excluding: own)
            .flatMap { NSRunningApplication(processIdentifier: $0) }.flatMap { app($0) }
    }
    /// The owner of the topmost window there, the menu bar and floating panels included. The
    /// system keeps clear windows over a whole display, which are nothing to look at. Owners
    /// and bounds need no Screen Recording permission; titles would, and are not read.
    public nonisolated static func owner(at point: CGPoint, in windows: [[String: Any]], display: CGRect, excluding own: pid_t) -> pid_t? {
        for window in windows {
            guard let pid = (window[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value, pid != own,
                  (window[kCGWindowAlpha as String] as? NSNumber)?.doubleValue != 0,
                  let bounds = window[kCGWindowBounds as String] as? NSDictionary,
                  let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary), rect.contains(point) else { continue }
            if (window[kCGWindowLayer as String] as? NSNumber)?.intValue != 0, rect.contains(display) { continue }
            return pid
        }
        return nil
    }
}

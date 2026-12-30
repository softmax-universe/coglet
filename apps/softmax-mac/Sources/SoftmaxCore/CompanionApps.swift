import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif

/// An app running on this Mac, keyed by the normalized bundle ID the router also sees.
public struct RunningCompanionApp: Equatable, Sendable {
    public let bundleID: String
    public let name: String
    public let pid: Int32
    public init(bundleID: String, name: String, pid: Int32) {
        self.bundleID = bundleID; self.name = name; self.pid = pid
    }
}

/// The app in front, every ordinary running app, and which of them the cogent can use
/// directly. Softmax itself is never listed.
public struct CompanionAppContext: Equatable, Sendable {
    public private(set) var places: [HubPlace] = []
    public private(set) var hasPlaceSnapshot = false
    public var foreground: RunningCompanionApp?
    public var running: [RunningCompanionApp]
    /// Companion domains attached to the router.
    public private(set) var domains: Set<String>
    /// Router-reported companion domains keyed by the foreground app's bundle ID.
    public private(set) var domainByBundleID: [String: String] = [:]
    /// Bundle ID of the browser whose extension is connected and confirmed enabled.
    /// An open native port alone is not usable.
    public var browserBundleID: String?
    /// The app the router was last told is in front. A faceless system agent taking focus
    /// makes it differ from `foreground`, which keeps the previous ordinary app.
    public private(set) var routerBundleID: String?
    public init(foreground: RunningCompanionApp? = nil, running: [RunningCompanionApp] = [],
                domains: Set<String> = [], browserBundleID: String? = nil) {
        self.foreground = foreground; self.running = running
        self.domains = domains; self.browserBundleID = browserBundleID
    }

    public mutating func updateApps(from other: CompanionAppContext) {
        if foreground != other.foreground || routerBundleID != other.routerBundleID { places = [] }
        foreground = other.foreground; running = other.running; routerBundleID = other.routerBundleID
    }

    /// The router ignores Softmax taking focus, so that leaves the last app standing.
    public mutating func routerTold(bundleID: String) {
        let lower = bundleID.lowercased()
        if lower != "com.softmax.app" && !lower.hasPrefix("com.softmax.app.") {
            if routerBundleID != bundleID { places = [] }
            routerBundleID = bundleID
        }
    }

    /// The router names the attached domain that owns the app in front, or `computer` when
    /// none does. An app behind it is known only from an unread update or from when it was
    /// last in front, so that stands until the app comes forward again.
    public mutating func routerReported(activeApp: String, pending: [HubPendingDomainUpdate] = []) {
        places = []; hasPlaceSnapshot = false
        domains.formUnion(pending.map(\.domain))
        // A report about some other app says nothing about the one shown in front.
        let described = routerBundleID == nil || routerBundleID == foreground?.bundleID ? foreground : nil
        if activeApp != CompanionApps.computerID {
            domains.insert(activeApp)
            if let described { domainByBundleID[described.bundleID] = activeApp }
        } else if let described {
            let domain = domainByBundleID.removeValue(forKey: described.bundleID)
                ?? CompanionApps.domain(bundleID: described.bundleID)
            // A late report can tie a domain to a second app. Detaching that one keeps
            // the domain for the app that still owns it.
            if let domain, !domainByBundleID.values.contains(domain) { domains.remove(domain) }
        }
    }
    public mutating func routerReported(places: [HubPlace]) {
        hasPlaceSnapshot = true
        self.places = places
        // The `computer` record is this app's own computer use, not a connection at the app in front.
        if let front = places.first(where: \.inFront), front.id.hasPrefix("app:"), !front.isComputerUse {
            let domain = String(front.id.dropFirst(4))
            domains.insert(domain)
            if let foreground { domainByBundleID[foreground.bundleID] = domain }
        }
    }
    public mutating func routerDisconnected() {
        places = []; hasPlaceSnapshot = false
        domains = []
        domainByBundleID = [:]
    }
}

/// One icon floating above Babybear.
public struct CompanionAppIcon: Equatable, Identifiable, Sendable {
    /// The companion domain, the browser's bundle ID, or `CompanionApps.computerID`.
    public let id: String
    public let label: String
    public let symbol: String
    public let app: RunningCompanionApp?
    public let pending: HubPendingDomainUpdate?
    public let place: HubPlace?
    public let isForeground: Bool
    /// The router lists a live connection at the place in front. Never taken from what the
    /// app or site says about itself, and it grants nothing.
    public let isConnected: Bool
    public var unread: Int { pending?.count ?? 0 }

    public init(id: String, label: String, symbol: String, app: RunningCompanionApp?,
                pending: HubPendingDomainUpdate?, isForeground: Bool, place: HubPlace? = nil,
                isConnected: Bool = false) {
        self.id = id; self.label = label; self.symbol = symbol
        self.place = place; self.isConnected = isConnected
        self.app = app; self.pending = pending; self.isForeground = isForeground
    }
}

public enum CompanionApps {
    public static let mindustryDomain = "mindustry"
    public static let minecraftDomain = "minecraft"
    /// The router's name for computer use, and the icon for an app reachable only that way.
    public static let computerID = "computer"
    public static let maxIcons = 5
    /// Mirrors the match rules CraftMax registers with the hub.
    static let minecraftBundleIDs: Set<String> = [
        "com.mojang.minecraft", "pomme-client", "java:minecraft-client", "com.softmax.craftmax.workspace"
    ]

    public static func domain(bundleID: String) -> String? {
        if minecraftBundleIDs.contains(bundleID) { return minecraftDomain }
        if ["mindustry.mac", "java:mindustry-client"].contains(bundleID) { return mindustryDomain }
        return nil
    }

    /// Only apps the cogent has its own connection to get their icon. The foreground app comes
    /// first, as a computer when it can be reached only through computer use. Then apps with
    /// unread updates, even if they are not running, then other running connected apps.
    /// Unread apps rank ahead of merely running ones so the cap never hides an update first.
    public static func icons(context: CompanionAppContext, pending: [HubPendingDomainUpdate]) -> [CompanionAppIcon] {
        let unread = pending.filter { $0.count > 0 }
        func domain(for app: RunningCompanionApp) -> String? {
            context.domainByBundleID[app.bundleID] ?? CompanionApps.domain(bundleID: app.bundleID)
        }
        func isConnected(_ app: RunningCompanionApp) -> Bool {
            guard let domain = domain(for: app) else { return app.bundleID == context.browserBundleID || (context.hasPlaceSnapshot && app.bundleID == "com.google.Chrome") }
            return context.domains.contains(domain) || unread.contains { $0.domain == domain }
        }
        // With place records, computer-use updates go on the front app's own icon.
        let computerUpdate = context.hasPlaceSnapshot ? unread.first { $0.domain == computerID } : nil
        var icons: [CompanionAppIcon] = []
        func add(_ app: RunningCompanionApp, isForeground: Bool) {
            let domain = domain(for: app)
            let id = domain ?? app.bundleID
            guard !icons.contains(where: { $0.id == id }) else { return }
            let update = unread.first { $0.domain == domain } ?? (isForeground && domain == nil ? computerUpdate : nil)
            let place = context.places.first { $0.id == "app:\(id)" }
            let label = place?.displayName ?? (domain == minecraftDomain ? "Minecraft" : domain == mindustryDomain ? "Mindustry" : app.name)
            icons.append(.init(id: id, label: label, symbol: update?.badge.symbol ?? symbol(label),
                               app: app, pending: update, isForeground: isForeground, place: place))
        }
        // The router lists local registrations until they disconnect, and a page only while it
        // is connected, so a record in front is itself the live connection.
        if let place = context.places.first(where: \.inFront), !place.isComputerUse {
            let id = place.id.hasPrefix("app:") ? String(place.id.dropFirst(4)) : place.id
            icons.append(.init(id: id, label: place.displayName, symbol: symbol(place.name),
                               app: context.foreground, pending: unread.first { $0.domain == id },
                               isForeground: true, place: place, isConnected: true))
        }
        if icons.isEmpty, let foreground = context.foreground {
            if isConnected(foreground) {
                add(foreground, isForeground: true)
            } else if context.hasPlaceSnapshot {
                // An ordinary app keeps its own icon.
                icons.append(.init(id: foreground.bundleID, label: foreground.name, symbol: symbol(foreground.name),
                                   app: foreground, pending: computerUpdate, isForeground: true))
            } else {
                icons.append(.init(id: computerID, label: "Computer use: \(foreground.name)", symbol: "",
                                   app: foreground, pending: nil, isForeground: true))
            }
        }
        for update in unread where !icons.contains(where: { $0.id == update.domain || $0.pending?.domain == update.domain }) {
            if let app = context.running.first(where: { domain(for: $0) == update.domain }) {
                add(app, isForeground: false)
            } else {
                let place = context.places.first { $0.id == "app:\(update.domain)" }
                icons.append(.init(id: update.domain, label: place?.displayName ?? update.badge.label,
                                   symbol: place.map { symbol($0.name) } ?? update.badge.symbol,
                                   app: nil, pending: update, isForeground: false, place: place))
            }
        }
        for app in context.running where app != context.foreground && isConnected(app) {
            add(app, isForeground: false)
        }
        return Array(icons.prefix(maxIcons))
    }

    static func symbol(_ label: String) -> String {
        label.first { $0.isLetter || $0.isNumber }.map { String($0).uppercased() } ?? "?"
    }
}

/// Icon cluster geometry in points, y growing upward from the bottom of the row.
/// The foreground icon sits centered over the head, higher and larger; the others
/// tuck in behind it on alternating sides, right first.
public enum CompanionIconLayout {
    public struct Slot: Equatable, Sendable {
        public let center: CGPoint
        public let diameter: CGFloat
    }
    public static let foregroundDiameter: CGFloat = 36
    public static let backgroundDiameter: CGFloat = 24
    public static let foregroundLift: CGFloat = 6
    public static let overlap: CGFloat = 3
    public static let spacing: CGFloat = 4
    public static let bottomPadding: CGFloat = 4
    /// Room for the notification dot, idle bob and shadow.
    public static let edgePadding: CGFloat = 8
    public static let rowHeight = bottomPadding + foregroundLift + foregroundDiameter + edgePadding

    /// `center.x` is relative to the middle of the head.
    public static func slots(_ icons: [CompanionAppIcon]) -> [Slot] {
        let hasForeground = icons.contains(where: \.isForeground)
        let step = backgroundDiameter + spacing
        let backgroundCount = icons.count - (hasForeground ? 1 : 0)
        var background = 0
        return icons.map { icon in
            if icon.isForeground {
                return Slot(center: CGPoint(x: 0, y: bottomPadding + foregroundLift + foregroundDiameter / 2),
                            diameter: foregroundDiameter)
            }
            defer { background += 1 }
            let x: CGFloat
            if hasForeground {
                let first = (foregroundDiameter + backgroundDiameter) / 2 - overlap
                x = (first + CGFloat(background / 2) * step) * (background.isMultiple(of: 2) ? 1 : -1)
            } else {
                x = (CGFloat(background) - CGFloat(backgroundCount - 1) / 2) * step
            }
            return Slot(center: CGPoint(x: x, y: bottomPadding + backgroundDiameter / 2),
                        diameter: backgroundDiameter)
        }
    }

    /// Symmetric about the head, so the foreground icon stays centered.
    public static func rowWidth(_ icons: [CompanionAppIcon]) -> CGFloat {
        let reach = slots(icons).map { abs($0.center.x) + $0.diameter / 2 }.max() ?? 0
        return reach == 0 ? 0 : (reach + edgePadding) * 2
    }
}

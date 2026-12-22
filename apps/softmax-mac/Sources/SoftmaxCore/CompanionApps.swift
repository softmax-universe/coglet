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

/// The app in front and every ordinary running app. Softmax itself is never listed.
public struct CompanionAppContext: Equatable, Sendable {
    public var foreground: RunningCompanionApp?
    public var running: [RunningCompanionApp]
    public init(foreground: RunningCompanionApp? = nil, running: [RunningCompanionApp] = []) {
        self.foreground = foreground; self.running = running
    }
}

/// One icon floating above Babybear.
public struct CompanionAppIcon: Equatable, Identifiable, Sendable {
    /// The companion domain when there is one, otherwise the bundle ID.
    public let id: String
    public let label: String
    public let symbol: String
    public let app: RunningCompanionApp?
    public let pending: HubPendingDomainUpdate?
    public let isForeground: Bool
    /// Softmax has a live link into the app. Running alone does not mean it can act there.
    public let isConnected: Bool
    public var unread: Int { pending?.count ?? 0 }

    public init(id: String, label: String, symbol: String, app: RunningCompanionApp?,
                pending: HubPendingDomainUpdate?, isForeground: Bool, isConnected: Bool = false) {
        self.id = id; self.label = label; self.symbol = symbol
        self.app = app; self.pending = pending; self.isForeground = isForeground
        self.isConnected = isConnected
    }
}

public enum CompanionApps {
    public static let minecraftDomain = "minecraft"
    public static let maxIcons = 5
    /// Mirrors the match rules CraftMax registers with the hub.
    static let minecraftBundleIDs: Set<String> = [
        "com.mojang.minecraft", "pomme-client", "java:minecraft-client", "com.softmax.craftmax.workspace"
    ]

    public static func domain(bundleID: String) -> String? {
        minecraftBundleIDs.contains(bundleID) ? minecraftDomain : nil
    }

    /// The foreground app comes first, whatever it is. Then apps with unread updates, even
    /// if they are not running, then running apps Babybear can work in.
    /// Unread apps rank ahead of merely running ones so the cap never hides an update first.
    public static func icons(context: CompanionAppContext, pending: [HubPendingDomainUpdate],
                             browserBundleIDs: Set<String>,
                             connectedBundleIDs: Set<String> = []) -> [CompanionAppIcon] {
        let unread = pending.filter { $0.count > 0 }
        var icons: [CompanionAppIcon] = []
        func add(_ app: RunningCompanionApp, isForeground: Bool) {
            let domain = domain(bundleID: app.bundleID)
            let id = domain ?? app.bundleID
            guard !icons.contains(where: { $0.id == id }) else { return }
            let update = unread.first { $0.domain == domain }
            let label = domain == minecraftDomain ? "Minecraft" : app.name
            icons.append(.init(id: id, label: label, symbol: update?.badge.symbol ?? symbol(label),
                               app: app, pending: update, isForeground: isForeground,
                               isConnected: connectedBundleIDs.contains(app.bundleID)))
        }
        if let foreground = context.foreground { add(foreground, isForeground: true) }
        for update in unread where !icons.contains(where: { $0.id == update.domain }) {
            if let app = context.running.first(where: { domain(bundleID: $0.bundleID) == update.domain }) {
                add(app, isForeground: false)
            } else {
                icons.append(.init(id: update.domain, label: update.badge.label, symbol: update.badge.symbol,
                                   app: nil, pending: update, isForeground: false))
            }
        }
        for app in context.running
        where domain(bundleID: app.bundleID) != nil || browserBundleIDs.contains(app.bundleID) {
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

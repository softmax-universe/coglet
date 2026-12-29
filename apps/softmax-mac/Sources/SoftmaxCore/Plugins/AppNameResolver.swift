import Foundation

/// An installed `.app` bundle the launcher may open. Only resolved bundles are ever launched.
public struct InstalledApp: Equatable, Sendable {
    public let name: String
    public let bundleID: String
    public let path: String
    public let steamAppID: String?
    public init(name: String, bundleID: String, path: String, steamAppID: String? = nil) {
        self.name = name; self.bundleID = bundleID; self.path = path; self.steamAppID = steamAppID
    }
}

public enum AppResolution: Equatable, Sendable {
    case app(InstalledApp)
    case ambiguous([InstalledApp])
    case notFound
}

/// Pure spoken-name -> installed app resolution: normalized exact display-name match,
/// then alias table, then token/prefix fuzzy match above a minimum score.
public struct AppNameResolver: Sendable {
    /// Spoken (normalized) name -> candidate bundle ids, first installed wins.
    /// CraftMax is a standalone app (bundle id `com.softmax.craftmax`), distinct from
    /// Minecraft. The "craft macs" / "kraft max" entries are speech-to-text variants.
    public static let defaultAliases: [String: [String]] = [
        "minecraft": ["com.mojang.minecraftlauncher"],
        "craftmax": ["com.softmax.craftmax"],
        "craft max": ["com.softmax.craftmax"],
        "craft macs": ["com.softmax.craftmax"],
        "kraft max": ["com.softmax.craftmax"]
    ]

    /// Asks the system (LaunchServices) where an app with this bundle id lives, for apps
    /// installed outside the scanned folders. Returns nil when unknown.
    public typealias BundleLookup = (String) -> InstalledApp?
    public static let minimumScore = 0.6
    /// Within this margin of the best score two fuzzy candidates are ambiguous.
    public static let ambiguityMargin = 0.1

    private let aliases: [String: [String]]
    public init(aliases: [String: [String]] = AppNameResolver.defaultAliases) {
        var normalized: [String: [String]] = [:]
        for (key, value) in aliases { normalized[Self.normalize(key)] = value }
        self.aliases = normalized
    }

    public static func normalize(_ text: String) -> String {
        VoiceCommandPrefilter.words(text).joined(separator: " ")
    }

    /// `lookup` is consulted only for alias bundle ids the scanned `apps` did not contain;
    /// it is never used for exact-name or fuzzy matches. A result is accepted only when its
    /// bundle id equals the alias id being looked up.
    public func resolve(_ spoken: [String], in apps: [InstalledApp],
                        lookup: BundleLookup? = nil) -> AppResolution {
        let query = spoken.joined(separator: " ")
        guard !query.isEmpty else { return .notFound }
        let named = apps.map { (app: $0, name: Self.normalize($0.name)) }
        // 1. Exact normalized display name (also with spaces removed: "craft max" ~ "CraftMax").
        let squashed = query.replacingOccurrences(of: " ", with: "")
        let exact = named.filter { $0.name == query || $0.name.replacingOccurrences(of: " ", with: "") == squashed }
        if let found = Self.collapse(exact.map(\.app)) { return found }
        // 2. Alias table, against installed bundles only.
        if let ids = aliases[query] ?? aliases[squashed] {
            for id in ids {
                if let app = apps.first(where: { $0.bundleID == id }) { return .app(app) }
            }
            // Not in the scan (e.g. a dev build outside /Applications): ask LaunchServices,
            // trusting the answer only if it is the very bundle id the alias names.
            if let lookup {
                for id in ids {
                    if let app = lookup(id), app.bundleID == id { return .app(app) }
                }
            }
        }
        // 3. Token / prefix fuzzy match with a minimum score.
        let scored = named.map { (app: $0.app, score: Self.score(query: spoken, name: $0.name)) }
            .filter { $0.score >= Self.minimumScore }.sorted { $0.score > $1.score }
        guard let best = scored.first else { return .notFound }
        let close = scored.filter { best.score - $0.score < Self.ambiguityMargin }.map(\.app)
        return Self.collapse(close) ?? .notFound
    }

    /// One app (or several entries for the same bundle id) -> that app; several distinct -> ambiguous.
    private static func collapse(_ apps: [InstalledApp]) -> AppResolution? {
        var seen = Set<String>(); let unique = apps.filter { seen.insert($0.bundleID).inserted }
        switch unique.count {
        case 0: return nil
        case 1: return .app(unique[0])
        default: return .ambiguous(Array(unique.prefix(3)))
        }
    }

    /// Fraction of query tokens matched by name tokens (equal, or a >=3 char prefix of one),
    /// scaled down when the name has many extra tokens so "safari" prefers "Safari" over
    /// "Safari Technology Preview".
    static func score(query: [String], name: String) -> Double {
        let nameTokens = name.split(separator: " ").map(String.init)
        guard !query.isEmpty, !nameTokens.isEmpty else { return 0 }
        var matched = 0.0
        for token in query {
            if nameTokens.contains(token) { matched += 1 }
            else if token.count >= 3, nameTokens.contains(where: { $0.hasPrefix(token) }) { matched += 0.8 }
        }
        let recall = matched / Double(query.count)
        let precision = min(1, Double(query.count) / Double(nameTokens.count))
        return recall * (0.75 + 0.25 * precision)
    }
}

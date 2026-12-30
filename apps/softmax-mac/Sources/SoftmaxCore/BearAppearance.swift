import Foundation

/// The shared appearance route's string values, not renderer IDs. Unknown names and
/// outfit are kept verbatim; an older renderer only falls back while drawing.
public struct BearAppearance: Codable, Equatable, Sendable {
    public var avatar: String
    public var colors: String
    public var outfit: String?
    public var explicit: Bool?
    public var revision: UInt64?

    public init(avatar: String, colors: String, outfit: String? = nil) {
        self.avatar = avatar
        self.colors = colors
        self.outfit = outfit
    }

    /// CUSTOMIZE.md: classic is an existing alias for catalog bear 1 (Biscuit).
    public var catalogBear: String { avatar == "classic" ? "biscuit" : avatar }
}

/// Read/cache compatibility for servers without explicit-choice/revision metadata.
/// Local choices stay protected until conditional sync acknowledges them.
/// Cache provenance is separate from the values: downloading a look is not a choice.
public struct BearAppearanceCache {
    private static let cachedKey = "cogentAppearanceCache"
    private static let localKey = "cogentAppearanceLocalChoice"
    private let defaults: UserDefaults
    private let preferences: BearPreferences

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        preferences = BearPreferences(defaults: defaults)
    }

    public var saved: BearAppearance? {
        defaults.data(forKey: Self.cachedKey).flatMap { try? JSONDecoder().decode(BearAppearance.self, from: $0) }
    }

    public var hasRecordedLocalChoice: Bool { defaults.bool(forKey: Self.localKey) }

    public var hasLocalChoice: Bool {
        if hasRecordedLocalChoice { return true }
        // Migrate existing app choices, including explicitly picked defaults.
        return saved == nil && (preferences.bear != nil || preferences.scheme != nil)
    }

    public func choseLocally() { defaults.set(true, forKey: Self.localKey) }

    public func acknowledgeLocalChoice(_ appearance: BearAppearance) {
        defaults.set(try? JSONEncoder().encode(appearance), forKey: Self.cachedKey)
        clearLocalChoice()
    }

    public func clearLocalChoice() { defaults.set(false, forKey: Self.localKey) }

    public func restore(saved: BearAppearance?, localChoice: Bool) {
        if let saved, let data = try? JSONEncoder().encode(saved) {
            defaults.set(data, forKey: Self.cachedKey)
        } else {
            defaults.removeObject(forKey: Self.cachedKey)
        }
        defaults.set(localChoice, forKey: Self.localKey)
    }

    /// Nil/failed reads never call this. A late reply cannot overwrite a local edit.
    @discardableResult public func receive(_ appearance: BearAppearance) -> Bool {
        guard !hasLocalChoice else { return false }
        guard let data = try? JSONEncoder().encode(appearance) else { return false }
        // "classic" is Biscuit on the route but Babybear in this app. An unchanged echo
        // of this Mac's saved Babybear must not turn it into Biscuit.
        let babybear = BearCatalog.classic.id
        let keepsBabybear = appearance.avatar == babybear && preferences.bear == babybear
            && saved?.avatar == babybear
        defaults.set(data, forKey: Self.cachedKey)
        if !keepsBabybear { preferences.bear = appearance.catalogBear }
        preferences.scheme = appearance.colors
        return true
    }
}

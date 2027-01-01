import Foundation

/// Durable conditional-save state. Identity is only a cache partition: the server
/// authenticates every request. No credential is persisted here.
public struct BearAppearanceSync {
    private let defaults: UserDefaults
    private let cache: BearAppearanceCache
    private let preferences: BearPreferences
    private let key = "bearAppearanceSync"
    private struct State: Codable {
        var owner: String?
        var revision: UInt64?
        var dirtyBear = false
        var dirtyColors = false
        var blocked = false
        var generation: UInt64 = 0
        var chosenBear: String?
        var chosenColors: String?
        var cached: BearAppearance?
        var localChoice = false
        var sent: Sent?
    }
    /// The last write sent and not yet answered. Kept with its account, so a reply that is
    /// late or lost (offline, quit, account switch) is still recognised as this app's own.
    private struct Sent: Codable {
        var revision: UInt64
        var avatar: String?
        var colors: String?
        var generation: UInt64
    }
    private var state: State {
        get { defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(State.self, from: $0) } ?? State() }
        nonmutating set { defaults.set(try? JSONEncoder().encode(newValue), forKey: key) }
    }
    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        cache = BearAppearanceCache(defaults: defaults)
        preferences = BearPreferences(defaults: defaults)
    }
    public var generation: UInt64 { state.generation }
    public var hasPendingChoice: Bool { state.dirtyBear || state.dirtyColors }
    /// A pending choice that may be sent. A conflict holds it until the next local edit.
    public var hasPushableChoice: Bool { hasPendingChoice && !state.blocked }

    /// Unverified claims only partition local state; never grant access.
    public static func account(token: String) -> String? {
        let parts = token.split(separator: ".")
        guard parts.count == 3 else { return nil }
        var payload = String(parts[1]).replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        payload += String(repeating: "=", count: (4 - payload.count % 4) % 4)
        guard let data = Data(base64Encoded: payload),
              let claims = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let issuer = claims["iss"] as? String, !issuer.isEmpty,
              let subject = claims["sub"] as? String, !subject.isEmpty else { return nil }
        return issuer + "\n" + subject
    }

    /// Choices saved before sync state existed. A download writes the preference and the
    /// cache together, so a value that differs from the cache was picked on this Mac.
    private func adoptEarlierChoices(_ s: inout State) {
        guard defaults.data(forKey: key) == nil else { return }
        s.dirtyBear = preferences.bear != nil && preferences.bear != cache.saved?.catalogBear
        s.dirtyColors = preferences.scheme != nil && preferences.scheme != cache.saved?.colors
        s.chosenBear = preferences.bear
        s.chosenColors = preferences.scheme
    }

    public func choose(bear: Bool) {
        var s = state
        adoptEarlierChoices(&s)
        if bear { s.dirtyBear = true; s.chosenBear = preferences.bear }
        else { s.dirtyColors = true; s.chosenColors = preferences.scheme }
        s.blocked = false
        s.generation &+= 1
        state = s
    }

    public func bind(owner: String) {
        var s = state
        guard s.owner != owner else { return }
        if s.owner == nil {
            adoptEarlierChoices(&s)
            s.chosenBear = preferences.bear
            s.chosenColors = preferences.scheme
        } else {
            // Retain offline choices and cache provenance for their account, never
            // carry them into or block the next account. Returning re-reads first.
            let archiveKey = key + ".accounts"
            var accounts = defaults.data(forKey: archiveKey).flatMap {
                try? JSONDecoder().decode([String: State].self, from: $0)
            } ?? [:]
            s.cached = cache.saved
            s.localChoice = cache.hasRecordedLocalChoice
            s.chosenBear = preferences.bear
            s.chosenColors = preferences.scheme
            accounts[s.owner!] = s
            let nextGeneration = s.generation &+ 1
            s = accounts[owner] ?? State()
            s.generation = nextGeneration
            defaults.set(try? JSONEncoder().encode(accounts), forKey: archiveKey)
            cache.restore(saved: s.cached, localChoice: s.localChoice)
            preferences.bear = s.chosenBear
            preferences.scheme = s.chosenColors
        }
        s.owner = owner
        s.revision = nil
        s.blocked = false
        s.generation &+= 1
        state = s
    }

    public struct Change: Encodable, Equatable, Sendable {
        public let if_revision: UInt64
        public let avatar: String?
        public let colors: String?
    }

    /// Read before write. Existing choices on both sides are a conflict, not a
    /// reason to upload whichever reply arrived last. A new local edit resolves it.
    public func read(_ appearance: BearAppearance, owner: String, generation: UInt64) -> Change? {
        var s = state
        guard s.owner == owner, s.generation == generation else { return nil }
        guard let revision = appearance.revision, let explicit = appearance.explicit else {
            if !hasPendingChoice { _ = cache.receive(appearance) }
            return nil
        }
        // The sent write landed but its reply did not: exactly one revision on, with its values.
        if let sent = s.sent, explicit, revision == sent.revision &+ 1,
           sent.avatar == nil || sent.avatar == appearance.avatar,
           sent.colors == nil || sent.colors == appearance.colors {
            acknowledge(sent, revision: revision, in: &s)
        }
        let dirty = s.dirtyBear || s.dirtyColors
        if dirty {
            if s.revision == nil && explicit { s.blocked = true }
            if let expected = s.revision, expected != revision { s.blocked = true }
        }
        s.revision = revision
        var change: Change?
        if dirty && !s.blocked {
            let next = Change(if_revision: revision,
                              avatar: s.dirtyBear ? preferences.bear : nil,
                              colors: s.dirtyColors ? preferences.scheme : nil)
            s.sent = Sent(revision: revision, avatar: next.avatar, colors: next.colors, generation: generation)
            change = next
        }
        state = s
        if !dirty {
            cache.acknowledgeLocalChoice(appearance)
            _ = cache.receive(appearance)
        }
        return change
    }

    /// `generation` names the read that produced the write. An edit made while it was in
    /// flight stays pending, against the revision the server now has.
    public func finish(_ appearance: BearAppearance, conflict: Bool, owner: String, generation: UInt64) {
        var s = state
        guard s.owner == owner, let sent = s.sent, sent.generation == generation,
              let revision = appearance.revision, appearance.explicit != nil else { return }
        if conflict {
            s.sent = nil
            s.revision = revision
            s.blocked = true
        } else {
            acknowledge(sent, revision: revision, in: &s)
        }
        state = s
        if !conflict && !s.dirtyBear && !s.dirtyColors {
            cache.acknowledgeLocalChoice(appearance)
            _ = cache.receive(appearance)
        }
    }

    /// Only fields still holding the sent value are saved; newer picks remain pending.
    private func acknowledge(_ sent: Sent, revision: UInt64, in s: inout State) {
        if let avatar = sent.avatar, preferences.bear == avatar { s.dirtyBear = false }
        if let colors = sent.colors, preferences.scheme == colors { s.dirtyColors = false }
        s.sent = nil
        s.revision = revision
        s.blocked = false
    }
}

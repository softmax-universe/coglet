import Foundation

/// A computer the user can screen share to by voice. `host` is a Tailscale MagicDNS name,
/// a `.local` Bonjour name or an IP address; it is validated by `RemoteComputerHost`.
public struct RemoteComputer: Codable, Equatable, Identifiable, Sendable {
    public var id: String
    public var name: String
    public var aliases: [String]
    public var host: String

    public init(id: String = UUID().uuidString.lowercased(), name: String, aliases: [String] = [], host: String) {
        self.id = id; self.name = name; self.aliases = aliases; self.host = host
    }
}

/// Pure host validation. A host is only a name or address: no scheme, credentials, port,
/// path, query or whitespace, at most 253 bytes, hostname / IPv4 / IPv6 charset only.
public enum RemoteComputerHost {
    public static let maxBytes = 253

    /// The trimmed host when valid, else nil.
    public static func validated(_ raw: String) -> String? {
        let host = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !host.isEmpty, host.utf8.count <= maxBytes else { return nil }
        if host.contains(":") { return isIPv6(host) ? host : nil }
        return isHostname(host) ? host : nil
    }

    /// RFC 1123 labels separated by dots (a single trailing dot is allowed). Pure-numeric
    /// dotted names must be real IPv4 addresses.
    private static func isHostname(_ host: String) -> Bool {
        var name = host
        if name.hasSuffix(".") { name.removeLast() }
        let labels = name.split(separator: ".", omittingEmptySubsequences: false)
        guard !labels.isEmpty else { return false }
        for label in labels {
            guard !label.isEmpty, label.utf8.count <= 63, !label.hasPrefix("-"), !label.hasSuffix("-") else { return false }
            for byte in label.utf8 {
                let ok = (byte >= 0x30 && byte <= 0x39) || (byte >= 0x41 && byte <= 0x5A)
                    || (byte >= 0x61 && byte <= 0x7A) || byte == 0x2D
                guard ok else { return false }
            }
        }
        if labels.allSatisfy({ $0.utf8.allSatisfy { $0 >= 0x30 && $0 <= 0x39 } }) { return isIPv4(name) }
        return true
    }

    private static func isIPv4(_ host: String) -> Bool {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return false }
        return parts.allSatisfy { part in
            guard !part.isEmpty, part.count <= 3, let value = Int(part) else { return false }
            return value <= 255 && (part.count == 1 || part.first != "0")
        }
    }

    /// Hex groups and colons only (an embedded IPv4 tail is allowed); at most one `::`.
    private static func isIPv6(_ host: String) -> Bool {
        guard host.utf8.count >= 2, host.utf8.allSatisfy({ byte in
            (byte >= 0x30 && byte <= 0x39) || (byte >= 0x41 && byte <= 0x46)
                || (byte >= 0x61 && byte <= 0x66) || byte == 0x3A || byte == 0x2E
        }) else { return false }
        let compressed = host.components(separatedBy: "::")
        guard compressed.count <= 2 else { return false }
        var groups: [Substring] = []
        for part in compressed where !part.isEmpty { groups += part.split(separator: ":", omittingEmptySubsequences: false) }
        guard !groups.contains(where: { $0.isEmpty }) else { return false }
        var count = 0
        for (index, group) in groups.enumerated() {
            if group.contains(".") {
                guard index == groups.count - 1, isIPv4(String(group)) else { return false }
                count += 2
            } else {
                guard group.count <= 4 else { return false }
                count += 1
            }
        }
        return compressed.count == 2 ? count < 8 : count == 8
    }

    /// `vnc://<host>`; IPv6 literals are bracketed. Nil for an invalid host.
    public static func vncURL(_ raw: String) -> URL? {
        guard let host = validated(raw) else { return nil }
        return URL(string: host.contains(":") ? "vnc://[\(host)]" : "vnc://\(host)")
    }
}

public enum RemoteComputerResolution: Equatable, Sendable {
    case computer(RemoteComputer)
    case ambiguous([RemoteComputer])
    case notFound
}

/// Pure spoken-name -> saved computer resolution: exact normalized name, then alias, then a
/// token fuzzy match above a minimum score. Spoken numbers map to digits so "Mac Mini One"
/// matches "mac-mini-1" and "Mac Mini 1".
public struct RemoteComputerMatcher: Sendable {
    public static let minimumScore = 0.6
    /// Within this margin of the best score two fuzzy candidates are ambiguous.
    public static let ambiguityMargin = 0.1

    private static let numbers: [String: String] = [
        "zero": "0", "one": "1", "two": "2", "three": "3", "four": "4", "five": "5", "six": "6",
        "seven": "7", "eight": "8", "nine": "9", "ten": "10", "eleven": "11", "twelve": "12"
    ]
    private static let filler: Set<String> = ["the", "my", "computer"]

    public init() {}

    /// Lowercased words with spoken numbers as digits; punctuation and hyphens separate words.
    public static func tokens(_ text: String) -> [String] {
        VoiceCommandPrefilter.words(text.replacingOccurrences(of: "-", with: " ")).map { numbers[$0] ?? $0 }
    }

    private static func key(_ text: String) -> String { tokens(text).joined(separator: " ") }

    public func resolve(_ spoken: [String], in computers: [RemoteComputer]) -> RemoteComputerResolution {
        var query = Self.tokens(spoken.joined(separator: " "))
        while let first = query.first, Self.filler.contains(first), query.count > 1 { query.removeFirst() }
        let text = query.joined(separator: " ")
        guard !text.isEmpty else { return .notFound }
        let squashed = text.replacingOccurrences(of: " ", with: "")
        let named = computers.map { (computer: $0, name: Self.key($0.name)) }
        // 1. Exact normalized name (also with spaces removed: "mac mini 1" ~ "macmini1").
        let exact = named.filter { $0.name == text || $0.name.replacingOccurrences(of: " ", with: "") == squashed }
        if let found = Self.collapse(exact.map(\.computer)) { return found }
        // 2. Alias.
        let aliased = computers.filter { computer in
            computer.aliases.contains { alias in
                let aliasKey = Self.key(alias)
                return aliasKey == text || aliasKey.replacingOccurrences(of: " ", with: "") == squashed
            }
        }
        if let found = Self.collapse(aliased) { return found }
        // 3. Token / prefix fuzzy match with a minimum score, over the name and every alias.
        let scored = computers.map { computer in
            (computer: computer, score: ([computer.name] + computer.aliases)
                .map { Self.score(query: query, name: Self.key($0)) }.max() ?? 0)
        }.filter { $0.score >= Self.minimumScore }.sorted { $0.score > $1.score }
        guard let best = scored.first else { return .notFound }
        let close = scored.filter { best.score - $0.score < Self.ambiguityMargin }.map(\.computer)
        return Self.collapse(close) ?? .notFound
    }

    /// One computer (or several entries with the same host) -> that computer; several -> ambiguous.
    private static func collapse(_ computers: [RemoteComputer]) -> RemoteComputerResolution? {
        var seen = Set<String>(); let unique = computers.filter { seen.insert($0.host.lowercased()).inserted }
        switch unique.count {
        case 0: return nil
        case 1: return .computer(unique[0])
        default: return .ambiguous(Array(unique.prefix(3)))
        }
    }

    /// Fraction of query tokens matched by name tokens (equal, or a >=3 char prefix of one),
    /// scaled down when the name has many extra tokens. Digit tokens must match exactly, so
    /// "mac mini 2" never scores against "mac mini 1" on the number alone.
    static func score(query: [String], name: String) -> Double {
        let nameTokens = name.split(separator: " ").map(String.init)
        guard !query.isEmpty, !nameTokens.isEmpty else { return 0 }
        let queryDigits = Set(query.filter { $0.allSatisfy(\.isNumber) })
        let nameDigits = Set(nameTokens.filter { $0.allSatisfy(\.isNumber) })
        guard queryDigits.isSubset(of: nameDigits) else { return 0 }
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

/// UserDefaults-backed list of saved computers. Only saved computers are voice-addressable.
public struct RemoteComputerStore {
    public static let defaultsKey = "plugins.screen-sharing.computers"
    public static let maxComputers = 64
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    /// Seeded the first time the list is loaded, only while the defaults key has never been
    /// written. Saving (even an empty list) writes the key, so a deleted seed stays deleted.
    public static let seed = RemoteComputer(
        id: "seed-mac-mini-one", name: "Mac Mini One",
        aliases: ["mac mini 1", "mini one", "daveey mini 1"], host: "daveey-mini-1")

    public func load() -> [RemoteComputer] {
        if defaults.object(forKey: Self.defaultsKey) == nil {
            save([Self.seed])
        }
        guard let data = defaults.data(forKey: Self.defaultsKey),
              let list = try? JSONDecoder().decode([RemoteComputer].self, from: data) else { return [] }
        // Re-validate on read: a hand-edited defaults value must never reach `vnc://`.
        return list.filter { RemoteComputerHost.validated($0.host) != nil }
    }

    /// Why `save` would drop this computer, or nil when it can be saved.
    public static func problem(_ computer: RemoteComputer) -> String? {
        let name = computer.name.trimmingCharacters(in: .whitespacesAndNewlines)
        if name.isEmpty { return "Enter a name." }
        if name.utf8.count > 128 { return "The name is too long." }
        if RemoteComputerHost.validated(computer.host) == nil {
            return "Host must be a name or IP address only: no vnc://, user:password@, port or path."
        }
        return nil
    }

    /// Saves an edited list. A row that can't be saved keeps its stored values, so only leaving
    /// a computer out of `edited` deletes it. `shown` has each rejected row as typed and every
    /// other row as stored; `problems` says what is wrong with the rejected ones.
    public func saveEdits(_ edited: [RemoteComputer]) -> (shown: [RemoteComputer], problems: [String]) {
        let before = Dictionary(load().map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        save(edited.compactMap { Self.problem($0) == nil ? $0 : before[$0.id] })
        let after = Dictionary(load().map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let shown = edited.compactMap { Self.problem($0) == nil ? after[$0.id] : $0 }
        let problems = edited.compactMap { computer -> String? in
            guard let problem = Self.problem(computer) else { return nil }
            guard let kept = before[computer.id] else { return "“\(computer.name)” was not saved. \(problem)" }
            return "“\(kept.name)” keeps its last saved values. \(problem)"
        }
        return (shown, problems)
    }

    /// Saves the list, dropping entries with an invalid host or an empty name.
    public func save(_ computers: [RemoteComputer]) {
        let clean = computers.compactMap { computer -> RemoteComputer? in
            let name = computer.name.trimmingCharacters(in: .whitespacesAndNewlines)
            guard Self.problem(computer) == nil,
                  let host = RemoteComputerHost.validated(computer.host) else { return nil }
            let aliases = computer.aliases.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                .filter { !$0.isEmpty && $0.utf8.count <= 128 }
            return RemoteComputer(id: computer.id, name: name, aliases: Array(aliases.prefix(16)), host: host)
        }
        guard let data = try? JSONEncoder().encode(Array(clean.prefix(Self.maxComputers))) else { return }
        defaults.set(data, forKey: Self.defaultsKey)
    }
}

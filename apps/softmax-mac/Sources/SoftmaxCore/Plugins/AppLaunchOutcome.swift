import Foundation

public enum AppLaunchOutcome: Equatable, Sendable {
    case launched, notFound, blocked, failed

    public var error: String {
        switch self {
        case .launched: return ""
        case .notFound: return "NotFound"
        case .blocked: return "Blocked"
        case .failed: return "FailedToStart"
        }
    }

    public var explanation: String {
        switch self {
        case .launched: return "The launch request was accepted."
        case .notFound: return "That installed app could not be found. No launch was requested from macOS."
        case .blocked: return "macOS blocked the launch. Check the app's permissions or Privacy & Security settings."
        case .failed: return "The app was found, but the launch request failed. It may need to be opened manually."
        }
    }

    /// Only known permission/policy denials are described as blocked; other failures are not
    /// guessed to be Gatekeeper, quarantine or a missing installation.
    public static func failure(_ error: NSError) -> Self {
        if error.domain == NSCocoaErrorDomain, [257, 513].contains(error.code) { return .blocked }
        if error.domain == NSOSStatusErrorDomain, [-54, -10004].contains(error.code) { return .blocked }
        if error.domain == NSPOSIXErrorDomain, [1, 13].contains(error.code) { return .blocked }
        return .failed
    }
}

extension AppNameResolver {
    /// Suggestions are advisory only, never a lower launch threshold.
    public func suggestions(for query: String, in apps: [InstalledApp]) -> [String] {
        let query = Self.normalize(query)
        guard !query.isEmpty else { return [] }
        func distance(_ left: String, _ right: String) -> Int {
            let right = Array(right.prefix(128))
            var row = Array(0...right.count)
            for (i, char) in left.prefix(128).enumerated() {
                var next = [i + 1]
                for (j, other) in right.enumerated() {
                    next.append(min(next[j] + 1, row[j + 1] + 1, row[j] + (char == other ? 0 : 1)))
                }
                row = next
            }
            return row.last ?? 0
        }
        var ranked: [(name: String, distance: Int)] = []
        for name in Set(apps.map(\.name)) {
            ranked.append((name, distance(query, Self.normalize(name))))
        }
        ranked.sort {
            if $0.distance == $1.distance { return $0.name < $1.name }
            return $0.distance < $1.distance
        }
        return ranked.prefix(5).map { $0.name }
    }
}

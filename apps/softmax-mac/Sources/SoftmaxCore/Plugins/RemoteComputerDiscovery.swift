import Foundation

/// A suggestion from Bonjour or Tailscale. Suggestions are never voice-addressable until the
/// user saves them as a `RemoteComputer`.
public struct DiscoveredComputer: Equatable, Identifiable, Sendable {
    public enum Origin: String, Sendable { case bonjour, tailscale }
    public let name: String
    public let host: String
    public let origin: Origin
    public var id: String { host.lowercased() }
    public init(name: String, host: String, origin: Origin) { self.name = name; self.host = host; self.origin = origin }
}

public enum RemoteComputerDiscovery {
    /// Known install locations of the Tailscale CLI; the first that exists is used.
    public static let tailscaleCLIPaths = [
        "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
        "/opt/homebrew/bin/tailscale", "/usr/local/bin/tailscale"
    ]

    /// Parses `tailscale status --json` into peer suggestions. Pure: no process, no network.
    /// Peers with an invalid MagicDNS name are skipped; the trailing dot is dropped.
    public static func parseTailscaleStatus(_ data: Data) -> [DiscoveredComputer] {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let peers = root["Peer"] as? [String: Any] else { return [] }
        var found: [DiscoveredComputer] = []
        for case let peer as [String: Any] in peers.values {
            guard var dns = peer["DNSName"] as? String, !dns.isEmpty else { continue }
            if dns.hasSuffix(".") { dns.removeLast() }
            guard let host = RemoteComputerHost.validated(dns) else { continue }
            let name = (peer["HostName"] as? String).flatMap { $0.isEmpty ? nil : String($0.prefix(128)) }
                ?? String(host.split(separator: ".").first ?? Substring(host))
            found.append(DiscoveredComputer(name: name, host: host, origin: .tailscale))
        }
        return found.sorted { ($0.name.lowercased(), $0.host) < ($1.name.lowercased(), $1.host) }
    }

    /// `<service name>.local` for a Bonjour `_rfb._tcp` result, nil when not a valid host.
    /// As macOS does for the local host name, apostrophes are dropped and accents folded away.
    public static func bonjourHost(serviceName: String) -> String? {
        let name = serviceName.filter { $0 != "'" && $0 != "’" }
            .folding(options: .diacriticInsensitive, locale: Locale(identifier: "en_US_POSIX"))
        let label = name.lowercased().map { $0.isLetter || $0.isNumber ? String($0) : "-" }.joined()
            .split(separator: "-", omittingEmptySubsequences: true).joined(separator: "-")
        guard !label.isEmpty else { return nil }
        return RemoteComputerHost.validated(label + ".local")
    }
}

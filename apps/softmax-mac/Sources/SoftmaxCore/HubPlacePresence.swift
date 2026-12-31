import Foundation
import CoreFoundation

/// Ephemeral, untrusted display claims from conversation v9. Never routing authority.
public struct HubPlace: Equatable, Sendable {
    public let id: String
    public let name: String
    public let icon: Data?
    public let inFront: Bool
    public init(id: String, name: String, icon: Data?, inFront: Bool) {
        self.id = id; self.name = name; self.icon = icon; self.inFront = inFront
    }
    public var siteHost: String? {
        guard let url = URL(string: id), ["https", "http"].contains(url.scheme),
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              url.path.isEmpty, let host = url.host, !host.isEmpty else { return nil }
        return host
    }
    var isComputerUse: Bool { id == "app:\(CompanionApps.computerID)" }
    /// One of the person's apps that answered through Cogora (ADR-0072). It sends no picture.
    public var isRuntimeApp: Bool { id.hasPrefix("app:runtime:") }
    public var displayName: String { siteHost.map { "\(name) (\($0))" } ?? name }

    static func decode(_ value: [String: Any]) -> HubPlace? {
        guard Set(value.keys) == ["id", "device", "attribution", "name", "icon", "coglets", "in_front"],
              let id = value["id"] as? String, (1...512).contains(id.utf8.count),
              !id.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }),
              let name = value["name"] as? String, (1...64).contains(name.count),
              name.unicodeScalars.allSatisfy({ $0 == " " || (!CharacterSet.controlCharacters.contains($0) && !CharacterSet.whitespacesAndNewlines.contains($0)) }),
              let attribution = value["attribution"] as? String, ["reported", "inferred", "unknown"].contains(attribution),
              let front = value["in_front"] as? NSNumber, CFGetTypeID(front) == CFBooleanGetTypeID(),
              let coglets = value["coglets"] as? [String], coglets.count <= 16,
              coglets.allSatisfy({ $0.hasPrefix("coglet:") && HubPairing.isHex(String($0.dropFirst(7))) }) else { return nil }
        if let device = value["device"] as? String {
            guard HubPairing.isHex(device) else { return nil }
        } else if !(value["device"] is NSNull) || attribution != "unknown" { return nil }
        var icon: Data?
        if !(value["icon"] is NSNull) {
            guard let raw = value["icon"] as? String, raw.utf8.count <= 10_924,
                  let bytes = Data(base64Encoded: raw), validPNG(bytes) else { return nil }
            icon = bytes
        }
        let place = HubPlace(id: id, name: name, icon: icon, inFront: front.boolValue)
        guard id.hasPrefix("app:") || (place.siteHost != nil && attribution == "inferred") else { return nil }
        return place
    }

    /// Bound dimensions before handing untrusted PNG data to a native decoder.
    static func validPNG(_ data: Data) -> Bool {
        guard (33...8192).contains(data.count),
              Array(data.prefix(8)) == [137, 80, 78, 71, 13, 10, 26, 10],
              Array(data[8..<16]) == [0, 0, 0, 13, 73, 72, 68, 82] else { return false }
        func dimension(_ offset: Int) -> UInt32 {
            data[offset..<offset + 4].reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
        }
        return (1...128).contains(dimension(16)) && (1...128).contains(dimension(20))
    }
}

extension ProcessHubLink {
    nonisolated static func decodePlaces(_ object: [String: Any]) -> [HubPlace]? {
        guard Set(object.keys) == ["type", "revision", "places", "pending_updates"],
              let revision = decodeStrictInt(object["revision"]), revision >= 0,
              let list = object["places"] as? [[String: Any]], list.count <= 33 else { return nil }
        let places = list.compactMap(HubPlace.decode)
        guard places.count == list.count, Set(places.map(\.id)).count == places.count,
              places.filter(\.inFront).count <= 1,
              list.reduce(0, { $0 + (($1["icon"] as? String)?.utf8.count ?? 0) }) <= 64 * 1024 else { return nil }
        return places
    }
}

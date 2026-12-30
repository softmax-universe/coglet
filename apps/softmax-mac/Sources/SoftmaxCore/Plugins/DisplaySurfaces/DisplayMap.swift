import Foundation

/// Coordinates are supplied by the caller. This adapter never requests the user's location.
public struct DisplayMap: Codable, Equatable, Sendable {
    public struct Coordinate: Codable, Equatable, Sendable {
        public let latitude: Double
        public let longitude: Double
        public init(latitude: Double, longitude: Double) {
            self.latitude = latitude; self.longitude = longitude
        }
        var valid: Bool { latitude.isFinite && longitude.isFinite && (-90...90).contains(latitude)
            && (-180...180).contains(longitude) }
    }
    public struct Pin: Codable, Equatable, Sendable {
        public let coordinate: Coordinate
        public let label: String
        public init(coordinate: Coordinate, label: String) { self.coordinate = coordinate; self.label = label }
    }
    public struct Region: Codable, Equatable, Sendable {
        public let center: Coordinate
        public let latitudeDelta: Double
        public let longitudeDelta: Double
        public init(center: Coordinate, latitudeDelta: Double, longitudeDelta: Double) {
            self.center = center; self.latitudeDelta = latitudeDelta; self.longitudeDelta = longitudeDelta
        }
    }
    /// A caller-supplied route, not a live directions or traffic estimate.
    public struct Route: Codable, Equatable, Sendable {
        public let coordinates: [Coordinate]
        public let label: String
        public let etaSeconds: Double?
        public init(coordinates: [Coordinate], label: String, etaSeconds: Double? = nil) {
            self.coordinates = coordinates; self.label = label; self.etaSeconds = etaSeconds
        }
    }
    public enum Style: String, Codable, Sendable { case standard, satellite, hybrid }
    public let pins: [Pin]
    public let region: Region
    public let style: Style
    public let route: Route?
    public init(pins: [Pin], region: Region, style: Style = .standard, route: Route? = nil) {
        self.pins = pins; self.region = region; self.style = style; self.route = route
    }

    public func validate() throws {
        func label(_ text: String) -> Bool { !text.isEmpty && text.utf8.count <= 256 }
        guard region.center.valid, region.latitudeDelta.isFinite, region.longitudeDelta.isFinite,
              region.latitudeDelta > 0, region.latitudeDelta <= 180,
              region.longitudeDelta > 0, region.longitudeDelta <= 360,
              pins.count <= 100, pins.allSatisfy({ $0.coordinate.valid && label($0.label) }) else {
            throw DisplaySurfaceError.invalidMap
        }
        if let route {
            guard (2...2000).contains(route.coordinates.count), route.coordinates.allSatisfy(\.valid),
                  label(route.label), route.etaSeconds.map({ $0.isFinite && $0 >= 0 && $0 <= 31_536_000 }) ?? true
            else { throw DisplaySurfaceError.invalidMap }
        }
    }
}

extension DisplayTools {
    nonisolated static let mapToolNames = ["display.show_map", "display.update_map"]
    var mapTools: [PluginTool] {
        Self.mapToolNames.map { name in
            let updating = name == "display.update_map"
            return PluginTool(name: name,
                description: "Show a native map or replace an agent-opened map in place. Supply map with region (center latitude/longitude, latitudeDelta 0-180, longitudeDelta 0-360), style (standard/satellite/hybrid), pins (up to 100 coordinate/label objects), optional route (2-2000 coordinates, label, optional caller-supplied etaSeconds). Coordinates in degrees; deltas must be positive. No device location or live directions are requested. Update requires id; show accepts title.",
                properties: updating ? ["map": Self.mapSchema, "id": PluginTool.string(AgentToolArguments.maxIDBytes)]
                    : ["map": Self.mapSchema, "title": PluginTool.string(AgentToolArguments.maxTitleBytes)],
                required: updating ? ["map", "id"] : ["map"],
                perform: { args in try self.showMap(args, updating: updating) })
        }
    }

    private static var mapSchema: [String: Any] {
        let number: [String: Any] = ["type": "number"]
        let coordinate: [String: Any] = ["type": "object", "additionalProperties": false,
            "properties": ["latitude": number, "longitude": number], "required": ["latitude", "longitude"]]
        return ["type": "object", "additionalProperties": false, "required": ["pins", "region", "style"],
            "properties": [
                "style": ["type": "string", "enum": ["standard", "satellite", "hybrid"]],
                "pins": ["type": "array", "maxItems": 100, "items": ["type": "object",
                    "properties": ["coordinate": coordinate, "label": PluginTool.string(256)],
                    "required": ["coordinate", "label"], "additionalProperties": false]],
                "region": ["type": "object", "properties": ["center": coordinate,
                    "latitudeDelta": number, "longitudeDelta": number],
                    "required": ["center", "latitudeDelta", "longitudeDelta"], "additionalProperties": false],
                "route": ["type": "object", "properties": ["coordinates": ["type": "array", "minItems": 2,
                    "maxItems": 2000, "items": coordinate], "label": PluginTool.string(256), "etaSeconds": number],
                    "required": ["coordinates", "label"], "additionalProperties": false]
            ]]
    }

    private func showMap(_ args: [String: Any], updating: Bool) throws -> [String: Any] {
        guard Set(args.keys).isSubset(of: updating ? ["map", "id"] : ["map", "title"]),
              let raw = args["map"] as? [String: Any], JSONSerialization.isValidJSONObject(raw) else {
            throw AgentToolArguments.Failure.invalid
        }
        let data = try JSONSerialization.data(withJSONObject: raw)
        guard data.count <= 256 * 1024 else { throw AgentToolArguments.Failure.invalid }
        let map = try JSONDecoder().decode(DisplayMap.self, from: data)
        try map.validate()
        let content = DisplayContent.map(map)
        do { try surfaces.validate(content) }
        catch DisplaySurfaceError.pluginDisabled { return ["error": "Unavailable"] }
        prune()
        if updating {
            guard let rawID = args["id"] as? String, let id = UUID(uuidString: rawID), opened.contains(id),
                  try surfaces.updateMap(id, map: map) else { return ["error": "Denied"] }
            return ["id": id.uuidString, "kind": "map"]
        }
        var title = "Map"
        if let rawTitle = args["title"] {
            guard let text = rawTitle as? String, text.utf8.count <= AgentToolArguments.maxTitleBytes else {
                throw AgentToolArguments.Failure.invalid
            }
            if !text.isEmpty { title = text }
        }
        let id = try surfaces.open(content, title: Self.titlePrefix + title)
        prune(); opened.append(id)
        return ["id": id.uuidString, "kind": "map"]
    }
}

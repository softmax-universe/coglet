import Foundation

/// A bounded 3D scene: one admitted local model, or procedural parts, plus camera, highlight and pins.
/// Distances are scene units, angles are degrees, +y is up.
public struct DisplayScene3D: Codable, Equatable, Sendable {
    public enum Shape: String, Codable, Sendable, CaseIterable { case box, sphere, cylinder, cone, capsule, torus, plane }
    public enum Lighting: String, Codable, Sendable, CaseIterable { case studio, soft, dramatic }
    public struct Part: Codable, Equatable, Sendable {
        public let id: String
        public let shape: Shape
        public let position: [Double]?
        /// The part's extent along x, y and z before rotation.
        public let size: [Double]?
        public let rotation: [Double]?
        /// `#RRGGBB`.
        public let color: String?
        public init(id: String, shape: Shape, position: [Double]? = nil, size: [Double]? = nil,
                    rotation: [Double]? = nil, color: String? = nil) {
            self.id = id; self.shape = shape; self.position = position; self.size = size
            self.rotation = rotation; self.color = color
        }
    }
    /// A callout anchored at a point, or at the center of a named part.
    public struct Pin: Codable, Equatable, Sendable {
        public let label: String
        public let position: [Double]?
        public let part: String?
        public init(label: String, position: [Double]? = nil, part: String? = nil) {
            self.label = label; self.position = position; self.part = part
        }
    }
    public struct Camera: Codable, Equatable, Sendable {
        public let target: [Double]?
        public let part: String?
        public let yaw: Double?
        public let pitch: Double?
        public let distance: Double?
        public init(target: [Double]? = nil, part: String? = nil, yaw: Double? = nil,
                    pitch: Double? = nil, distance: Double? = nil) {
            self.target = target; self.part = part; self.yaw = yaw; self.pitch = pitch; self.distance = distance
        }
    }

    /// A `file://` URL of a `.usdz` or `.obj` model. Admission is the display URL policy's.
    public let model: String?
    public let parts: [Part]?
    public let lighting: Lighting?
    public let pins: [Pin]?
    public let highlight: [String]?
    public let camera: Camera?

    public init(model: String? = nil, parts: [Part]? = nil, lighting: Lighting? = nil, pins: [Pin]? = nil,
                highlight: [String]? = nil, camera: Camera? = nil) {
        self.model = model; self.parts = parts; self.lighting = lighting
        self.pins = pins; self.highlight = highlight; self.camera = camera
    }

    public static let modelExtensions: Set<String> = ["usdz", "obj"]
    public static let maxModelBytes = 32 * 1024 * 1024
    public static let maxParts = 64
    public static let maxNameBytes = 64
    public var modelURL: URL? { model.flatMap { URL(string: $0) } }

    public static func validName(_ name: String) -> Bool { !name.isEmpty && name.utf8.count <= maxNameBytes }

    public func validate() throws {
        func vector(_ value: [Double]?, _ range: ClosedRange<Double> = -10_000...10_000) -> Bool {
            value.map { $0.count == 3 && $0.allSatisfy { $0.isFinite && range.contains($0) } } ?? true
        }
        func number(_ value: Double?, _ range: ClosedRange<Double>) -> Bool {
            value.map { $0.isFinite && range.contains($0) } ?? true
        }
        func color(_ value: String?) -> Bool {
            value.map { $0.count == 7 && $0.first == "#" && $0.dropFirst().allSatisfy(\.isHexDigit) } ?? true
        }
        let parts = self.parts ?? []
        let ids = Set(parts.map(\.id))
        // Exactly one source of geometry.
        guard (model == nil) != parts.isEmpty, parts.count <= Self.maxParts, ids.count == parts.count,
              parts.allSatisfy({ Self.validName($0.id) && vector($0.position) && vector($0.size, 0.001...10_000)
                  && vector($0.rotation) && color($0.color) })
        else { throw DisplaySurfaceError.invalidScene }
        if model != nil {
            guard let url = modelURL, url.isFileURL, Self.modelExtensions.contains(url.pathExtension.lowercased())
            else { throw DisplaySurfaceError.invalidScene }
        }
        // A model's part names are only known once it is loaded; unknown ones are ignored there.
        func known(_ name: String) -> Bool { Self.validName(name) && (model != nil || ids.contains(name)) }
        guard (pins ?? []).count <= 16, (pins ?? []).allSatisfy({ pin in
                  !pin.label.isEmpty && pin.label.utf8.count <= 256 && (pin.position == nil) != (pin.part == nil)
                      && vector(pin.position) && (pin.part.map(known) ?? true)
              }),
              (highlight ?? []).count <= 32, (highlight ?? []).allSatisfy(known),
              camera.map({ camera in
                  vector(camera.target) && (camera.part.map(known) ?? true) && number(camera.yaw, -360...360)
                      && number(camera.pitch, -SceneOrbit.maxPitch...SceneOrbit.maxPitch)
                      && number(camera.distance, 0.01...100_000)
              }) ?? true
        else { throw DisplaySurfaceError.invalidScene }
    }
}

/// The camera as an orbit around a target. Pure math, so gestures, fly-tos and pin projection are testable.
public struct SceneOrbit: Equatable, Sendable {
    public static let fieldOfView = 45.0
    public static let maxPitch = 89.0
    public var target: SIMD3<Double>
    public var yaw: Double
    public var pitch: Double
    public var distance: Double

    public init(target: SIMD3<Double> = .zero, yaw: Double = 30, pitch: Double = 20, distance: Double = 5) {
        self.target = target; self.yaw = yaw; self.pitch = pitch; self.distance = distance
    }

    /// Fit a bounding sphere inside both axes of a vertically specified perspective lens.
    /// Before layout supplies a usable viewport, use a square projection.
    public static func framingDistance(radius: Double, width: Double = 1, height: Double = 1) -> Double {
        let aspect = width.isFinite && height.isFinite && width > 0 && height > 0 ? width / height : 1
        let vertical = fieldOfView / 2 * .pi / 180
        let limiting = atan(tan(vertical) * min(1, aspect))
        return max(radius, 0.05) / sin(limiting) * 1.1
    }

    /// The view a scene asks for. Explicit camera distances override automatic framing.
    public static func home(_ camera: DisplayScene3D.Camera?, center: SIMD3<Double>, radius: Double,
                            width: Double = 1, height: Double = 1) -> SceneOrbit {
        var orbit = SceneOrbit(target: center, distance: framingDistance(radius: radius, width: width, height: height))
        if let t = camera?.target, t.count == 3 { orbit.target = SIMD3(t[0], t[1], t[2]) }
        orbit.yaw = camera?.yaw ?? orbit.yaw
        orbit.pitch = camera?.pitch ?? orbit.pitch
        orbit.distance = camera?.distance ?? orbit.distance
        return orbit
    }

    private var offset: SIMD3<Double> {
        let y = yaw * .pi / 180, p = pitch * .pi / 180
        return SIMD3(cos(p) * sin(y), sin(p), cos(p) * cos(y))
    }
    public var position: SIMD3<Double> { target + offset * distance }

    private var basis: (right: SIMD3<Double>, up: SIMD3<Double>, forward: SIMD3<Double>) {
        let forward = -offset
        let y = yaw * .pi / 180
        let right = SIMD3(cos(y), 0, -sin(y))
        let up = SIMD3(right.y * forward.z - right.z * forward.y, right.z * forward.x - right.x * forward.z,
                       right.x * forward.y - right.y * forward.x)
        return (right, up, forward)
    }

    /// Drag deltas in points, y growing downwards.
    public mutating func orbit(dx: Double, dy: Double) {
        yaw = (yaw - dx * 0.4).truncatingRemainder(dividingBy: 360)
        pitch = min(Self.maxPitch, max(-Self.maxPitch, pitch + dy * 0.4))
    }
    public mutating func pan(dx: Double, dy: Double, viewHeight: Double) {
        let scale = 2 * distance * tan(Self.fieldOfView / 2 * .pi / 180) / max(viewHeight, 1)
        let (right, up, _) = basis
        target += up * (dy * scale) - right * (dx * scale)
    }
    /// A factor below 1 moves closer.
    public mutating func zoom(_ factor: Double) {
        guard factor.isFinite, factor > 0 else { return }
        distance = min(100_000, max(0.01, distance * factor))
    }

    /// One frame of a fly-to: eased, turning the short way around.
    public func flying(to end: SceneOrbit, progress: Double) -> SceneOrbit {
        if progress >= 1 { return end }
        let t = max(0, progress), eased = t * t * (3 - 2 * t)
        let turn = (end.yaw - yaw).remainder(dividingBy: 360)
        return SceneOrbit(target: target + (end.target - target) * eased, yaw: yaw + turn * eased,
                          pitch: pitch + (end.pitch - pitch) * eased,
                          distance: distance + (end.distance - distance) * eased)
    }

    /// Where a world point lands in a view (origin top left), or nil when it is behind the camera.
    public func project(_ point: SIMD3<Double>, width: Double, height: Double) -> (x: Double, y: Double)? {
        let relative = point - position
        let (right, up, forward) = basis
        let depth = (relative * forward).sum()
        guard depth > 0.001, width > 0, height > 0 else { return nil }
        let focal = height / 2 / tan(Self.fieldOfView / 2 * .pi / 180)
        return (width / 2 + focal * (relative * right).sum() / depth,
                height / 2 - focal * (relative * up).sum() / depth)
    }
}

extension DisplaySurfaceManager {
    /// Updates only an existing scene; validation precedes any visible change.
    public func updateScene(_ id: SurfaceID, scene: DisplayScene3D) throws -> Bool {
        try validate(.scene3d(scene))
        guard let index = surfaces.firstIndex(where: { $0.id == id }),
              case .scene3d = surfaces[index].content,
              windows[id]?.updateScene(scene) == true else { return false }
        surfaces[index] = DisplaySurfaceInfo(id: id, title: surfaces[index].title, content: .scene3d(scene))
        return true
    }

    /// The named parts of an open scene, or nil when its model could not be read.
    func sceneParts(_ id: SurfaceID) -> [String]? { windows[id]?.sceneParts }
}

extension DisplayTools {
    nonisolated static let sceneToolNames = ["display.show_3d", "display.update_3d"]
    var sceneTools: [PluginTool] {
        Self.sceneToolNames.map { name in
            let updating = name == "display.update_3d"
            return PluginTool(name: name,
                description: updating
                    ? "Replace an agent-opened 3D scene in place with a complete scene object. A changed camera flies there; highlight and pins are replaced. Requires id."
                    : "Show an interactive 3D scene (orbit, pan, zoom, reset). Give either model (file URL of a .usdz or .obj in the surfaces folder) or parts (procedural shapes; size is the extent, +y up, rotation in degrees). Optional lighting, camera, highlight (part names) and callout pins (position or part). The result lists the part names.",
                properties: updating ? ["scene": Self.sceneSchema, "id": PluginTool.string(AgentToolArguments.maxIDBytes)]
                    : ["scene": Self.sceneSchema, "title": PluginTool.string(AgentToolArguments.maxTitleBytes)],
                required: updating ? ["id", "scene"] : ["scene"],
                perform: { args in try self.showScene(args, updating: updating) })
        }
    }

    private static var sceneSchema: [String: Any] {
        let number: [String: Any] = ["type": "number"]
        let vector: [String: Any] = ["type": "array", "minItems": 3, "maxItems": 3, "items": number]
        let name = PluginTool.string(DisplayScene3D.maxNameBytes)
        func object(_ properties: [String: Any], _ required: [String] = []) -> [String: Any] {
            ["type": "object", "additionalProperties": false, "properties": properties, "required": required]
        }
        return object([
            "model": PluginTool.string(DisplayURLPolicy.maxURLBytes),
            "parts": ["type": "array", "maxItems": DisplayScene3D.maxParts, "items": object([
                "id": name, "shape": ["type": "string", "enum": DisplayScene3D.Shape.allCases.map(\.rawValue)],
                "position": vector, "size": vector, "rotation": vector, "color": PluginTool.string(7)
            ], ["id", "shape"])],
            "lighting": ["type": "string", "enum": DisplayScene3D.Lighting.allCases.map(\.rawValue)],
            "camera": object(["target": vector, "part": name, "yaw": number, "pitch": number, "distance": number]),
            "highlight": ["type": "array", "maxItems": 32, "items": name],
            "pins": ["type": "array", "maxItems": 16, "items": object(
                ["label": PluginTool.string(256), "position": vector, "part": name], ["label"])]
        ])
    }

    private func showScene(_ args: [String: Any], updating: Bool) throws -> [String: Any] {
        guard Set(args.keys).isSubset(of: updating ? ["scene", "id"] : ["scene", "title"]),
              let raw = args["scene"] as? [String: Any], JSONSerialization.isValidJSONObject(raw) else {
            throw AgentToolArguments.Failure.invalid
        }
        let data = try JSONSerialization.data(withJSONObject: raw)
        guard data.count <= 64 * 1024 else { throw AgentToolArguments.Failure.invalid }
        let scene = try JSONDecoder().decode(DisplayScene3D.self, from: data)
        let content = DisplayContent.scene3d(scene)
        do { try surfaces.validate(content) }
        catch DisplaySurfaceError.pluginDisabled { return ["error": "Unavailable"] }
        prune()
        let id: SurfaceID
        if updating {
            guard let rawID = args["id"] as? String, let existing = UUID(uuidString: rawID), opened.contains(existing)
            else { return ["error": "Denied"] }
            guard try surfaces.updateScene(existing, scene: scene) else { return ["error": "Denied"] }
            id = existing
        } else {
            var title = "3D scene"
            if let rawTitle = args["title"] {
                guard let text = rawTitle as? String, text.utf8.count <= AgentToolArguments.maxTitleBytes else {
                    throw AgentToolArguments.Failure.invalid
                }
                if !text.isEmpty { title = text }
            }
            do { id = try surfaces.open(content, title: Self.titlePrefix + title) }
            catch DisplaySurfaceError.unreadableScene { return ["error": "Unsupported"] }
            prune(); opened.append(id)
        }
        return ["id": id.uuidString, "kind": "scene3d", "parts": surfaces.sceneParts(id) ?? []]
    }
}

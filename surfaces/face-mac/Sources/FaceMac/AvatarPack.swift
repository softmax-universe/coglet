import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

public struct AvatarPackError: Error, Equatable {
    public let reason: String
}

/// A local avatar-pack v1 directory (`spec/avatar-pack.md`), bound to BearKit's resource layout.
///
/// Admission is narrower than the authoring checker: every `.bear` file must be byte-identical to the
/// bundled file of the same name, so no pack geometry reaches a parser or Metal. Only the checked
/// colors and behaviors of `pack.json` are added to copies of the bundled resources.
/// The caller owns the directory: it must be the signed-in owner's private, unchanging snapshot.
public struct AvatarPack {
    /// The saved appearance. The app may store it and pass it back to `bind`.
    public struct Choice: Codable, Equatable, Sendable {
        public var avatar, style, colors, behavior, outfit: String
        public init(avatar: String, style: String = "original", colors: String = "original",
                    behavior: String = "idle", outfit: String = "none") {
            (self.avatar, self.style, self.colors, self.behavior, self.outfit) = (avatar, style, colors, behavior, outfit)
        }
    }

    /// A checked rigid accessory with its fit for the chosen avatar. BearKit does not draw it yet.
    public struct Outfit: Equatable, Sendable {
        public let id, point, role: String
        public let vertices: [[Double]]
        public let triangles: [[Int]]
        public let offset, scale: [Double]
    }

    /// What to give BearKit: `BearAssets(folder:)`, then `BearController(assets:bear:scheme:)`,
    /// then `setState(behavior)` when `loops`, else `play(behavior)`.
    public struct Binding {
        public let folder: URL
        public let bear: Int
        public let scheme: String
        public let behavior: String
        public let loops: Bool
        /// `original`, `plush` or `clay`. BearKit has no style variants yet.
        public let style: String
        public let outfit: Outfit?
    }

    private struct Avatar {
        let file: String
        let number: Int
        let palette: [String: String]
        let points: Set<String>
    }

    private struct Accessory {
        let point, role: String
        let vertices: [[Double]]
        let triangles: [[Int]]
        let fits: [String: (offset: [Double], scale: [Double])]
    }

    public let id: String
    /// The choice written in `pack.json`.
    public let choice: Choice
    public var avatarIDs: [String] { avatars.keys.sorted() }

    private let bundled: URL
    private var avatars: [String: Avatar] = [:]
    private var styles: [String: String] = [:]
    private var colors: [String: [String: String]] = [:]
    private var behaviors: [String: (length: Double, loop: Bool, keys: [String: [[Double]]])] = [:]
    private var outfits: [String: Accessory] = [:]

    /// `bundled` is the app's own resource folder (`BearKitResources.folder`). Reads only local files.
    public init(directory: URL, bundled: URL) throws {
        let files = FileManager.default
        try need((try? files.attributesOfItem(atPath: directory.path))?[.type] as? FileAttributeType == .typeDirectory,
                 "pack directory")
        let names = Set(try files.contentsOfDirectory(atPath: directory.path))
        try need(names.count <= 11 && names.contains("pack.json"), "pack files")
        var json = PackJSON(try Self.read(directory.appendingPathComponent("pack.json"), limit: 1 << 20))
        let manifest = try object(try json.document(), ["version", "id", "avatars", "styles", "colors",
                                                        "behaviors", "outfits", "choice"])
        try need(manifest["version"] as? Int == 1, "pack version")
        id = try identifier(manifest["id"])
        self.bundled = bundled

        let channels = try Self.strings(bundled.appendingPathComponent("behaviors.json"), "channels", key: "name")
        let roles = try Self.strings(bundled.appendingPathComponent("schemes.json"), "roles", key: nil)
        let assets = try files.contentsOfDirectory(atPath: bundled.path)

        let listed = try array(manifest["avatars"], 1...10)
        var expected: Set<String> = ["pack.json"]
        for item in listed {
            let entry = try object(item, ["id", "file", "profile"])
            let aid = try identifier(entry["id"])
            try need(avatars[aid] == nil && entry["profile"] as? String == "bearkit-1", "duplicate avatar or profile")
            try need(entry["file"] as? String == aid + ".bear", "local bear filename")
            expected.insert(aid + ".bear")
            guard let file = assets.first(where: { $0.hasSuffix("-\(aid).bear") }),
                  let number = Int(file.prefix { $0 != "-" }) else { throw AvatarPackError(reason: "avatar is not bundled") }
            let trusted = try Data(contentsOf: bundled.appendingPathComponent(file))
            try need(try Self.read(directory.appendingPathComponent(aid + ".bear"), limit: trusted.count) == trusted,
                     "geometry differs from the bundled avatar")
            let header = try Self.header(trusted)
            avatars[aid] = Avatar(file: file, number: number, palette: header.palette, points: header.points)
        }
        try need(names == expected, "unlisted or missing file")

        for (iid, item) in try parts(manifest["styles"], reserved: "original") {
            let kind = try object(item, ["id", "kind"])["kind"] as? String
            try need(kind == "plush" || kind == "clay", "style kind")
            styles[iid] = kind
        }
        for (iid, item) in try parts(manifest["colors"], reserved: "original") {
            guard let sheet = try object(item, ["id", "roles"])["roles"] as? [String: Any] else {
                throw AvatarPackError(reason: "color roles")
            }
            var checked: [String: String] = [:]
            for (role, value) in sheet {
                guard roles.contains(role), let color = value as? String, color.utf8.count == 7, color.first == "#",
                      color.dropFirst().allSatisfy(\.isHexDigit) else { throw AvatarPackError(reason: "color") }
                checked[role] = color
            }
            colors[iid] = checked
        }
        for (iid, item) in try parts(manifest["behaviors"], reserved: "idle") {
            let behavior = try object(item, ["id", "length", "loop", "keys"])
            let length = try number(behavior["length"], 0.1...60)
            guard let loop = behavior["loop"] as? Bool, let keys = behavior["keys"] as? [String: Any], keys.count <= 64
            else { throw AvatarPackError(reason: "behavior fields") }
            var tracks: [String: [[Double]]] = [:]
            for (channel, value) in keys {
                try need(channels.contains(channel), "behavior channel")
                let range: ClosedRange<Double> = channel == "b_sq" || channel == "h_sq" ? 0.3...3 : -180...180
                var last = -1.0
                tracks[channel] = try array(value, 1...256).map {
                    let key = try vector($0, count: 2, -10_000...10_000)
                    try need(key[0] >= 0 && key[0] > last && key[0] <= length && range.contains(key[1]), "behavior key")
                    last = key[0]
                    return key
                }
            }
            behaviors[iid] = (length, loop, tracks)
        }
        for (iid, item) in try parts(manifest["outfits"], reserved: "none") {
            outfits[iid] = try Self.accessory(item, roles: roles, avatars: avatars)
        }

        let saved = try object(manifest["choice"], ["avatar", "style", "colors", "behavior", "outfit"])
        guard let avatar = saved["avatar"] as? String, let style = saved["style"] as? String,
              let color = saved["colors"] as? String, let behavior = saved["behavior"] as? String,
              let outfit = saved["outfit"] as? String, avatars[avatar] != nil,
              style == "original" || styles[style] != nil, color == "original" || colors[color] != nil,
              behavior == "idle" || behaviors[behavior] != nil,
              outfit == "none" || outfits[outfit]?.fits[avatar] != nil
        else { throw AvatarPackError(reason: "unresolved choice") }
        choice = Choice(avatar: avatar, style: style, colors: color, behavior: behavior, outfit: outfit)
    }

    /// Writes a BearKit resource folder for `saved` (default: the pack's choice) into the new directory
    /// `destination`. Returns nil, writing nothing, when the pack no longer has the saved avatar: draw the
    /// bundled face then. Other missing parts fall back to original, idle and none; `saved` is not changed.
    public func bind(_ saved: Choice? = nil, into destination: URL) throws -> Binding? {
        let saved = saved ?? choice
        guard let avatar = avatars[saved.avatar] else { return nil }
        let files = FileManager.default
        // mkdir is exclusive, unlike FileManager.createDirectory, which accepts an existing folder.
        // Enter cleanup only after this invocation has created the destination (also refuses links).
        guard destination.isFileURL else { throw AvatarPackError(reason: "local destination required") }
        let created = destination.withUnsafeFileSystemRepresentation { path in
            path.map { mkdir($0, 0o700) } ?? -1
        }
        guard created == 0 else { throw AvatarPackError(reason: "cannot create new binding directory") }
        do {
            for name in [avatar.file, "props.bear"] {
                try files.copyItem(at: bundled.appendingPathComponent(name), to: destination.appendingPathComponent(name))
            }
            var scheme = "original"
            var sheet: [String: Any]?
            if let roles = colors[saved.colors] {
                scheme = "pack:" + saved.colors
                // BearKit replaces the whole palette, so lay the partial sheet over the avatar's own.
                sheet = ["name": scheme, "label": saved.colors,
                         "colors": avatar.palette.merging(roles) { $1 }]
            }
            try extend("schemes.json", "schemes", with: sheet, into: destination)
            var behavior = "idle", loops = true
            var entry: [String: Any]?
            if let chosen = behaviors[saved.behavior] {
                behavior = "pack:" + saved.behavior
                loops = chosen.loop
                entry = ["name": behavior, "group": "state", "about": "avatar pack", "length": chosen.length,
                         "loop": chosen.loop, "intensity": 1, "keys": chosen.keys]
                if !chosen.loop { entry?["next"] = "idle" }
            }
            try extend("behaviors.json", "behaviors", with: entry, into: destination)
            var outfit: Outfit?
            if let part = outfits[saved.outfit], let fit = part.fits[saved.avatar] {
                outfit = Outfit(id: saved.outfit, point: part.point, role: part.role, vertices: part.vertices,
                                triangles: part.triangles, offset: fit.offset, scale: fit.scale)
            }
            return Binding(folder: destination, bear: avatar.number, scheme: scheme, behavior: behavior,
                           loops: loops, style: styles[saved.style] ?? "original", outfit: outfit)
        } catch {
            try? files.removeItem(at: destination)
            throw error
        }
    }

    private func extend(_ name: String, _ list: String, with entry: [String: Any]?, into destination: URL) throws {
        let source = bundled.appendingPathComponent(name), target = destination.appendingPathComponent(name)
        guard let entry else { return try FileManager.default.copyItem(at: source, to: target) }
        guard var file = try JSONSerialization.jsonObject(with: Data(contentsOf: source)) as? [String: Any],
              let items = file[list] as? [Any] else { throw AvatarPackError(reason: "bundled resources") }
        file[list] = items + [entry]
        try JSONSerialization.data(withJSONObject: file).write(to: target)
    }

    private static func accessory(_ item: Any, roles: Set<String>, avatars: [String: Avatar]) throws -> Accessory {
        let part = try object(item, ["id", "point", "vertices", "triangles", "role", "fits"])
        guard let point = part["point"] as? String, ["chest", "headc", "hip"].contains(point),
              let role = part["role"] as? String, roles.contains(role), let fits = part["fits"] as? [String: Any]
        else { throw AvatarPackError(reason: "outfit attachment or role") }
        let vertices = try array(part["vertices"], 3...4096).map { try vector($0, count: 3, -4...4) }
        let triangles: [[Int]] = try array(part["triangles"], 1...8192).map {
            guard let triangle = $0 as? [Int], triangle.count == 3, Set(triangle).count == 3,
                  triangle.allSatisfy(vertices.indices.contains) else { throw AvatarPackError(reason: "triangle") }
            return triangle
        }
        var checked: [String: (offset: [Double], scale: [Double])] = [:]
        for (aid, value) in fits {
            guard let avatar = avatars[aid], avatar.points.contains(point) else {
                throw AvatarPackError(reason: "fit avatar or attachment")
            }
            let fit = try object(value, ["offset", "scale"])
            checked[aid] = (try vector(fit["offset"], count: 3, -4...4), try vector(fit["scale"], count: 3, 0.01...4))
        }
        return Accessory(point: point, role: role, vertices: vertices, triangles: triangles, fits: checked)
    }

    private static func read(_ file: URL, limit: Int) throws -> Data {
        let attributes = try FileManager.default.attributesOfItem(atPath: file.path)
        let mode = (attributes[.posixPermissions] as? NSNumber)?.intValue ?? 0o111
        try need(attributes[.type] as? FileAttributeType == .typeRegular && mode & 0o111 == 0, "not a plain file")
        try need((attributes[.size] as? NSNumber).map { $0.intValue <= limit } == true, "file too large")
        return try Data(contentsOf: file)
    }

    private static func strings(_ file: URL, _ list: String, key: String?) throws -> Set<String> {
        let root = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any]
        let items = root?[list] as? [Any] ?? []
        guard let key else { return Set(items.compactMap { $0 as? String }) }
        return Set(items.compactMap { ($0 as? [String: Any])?[key] as? String })
    }

    /// Palette and attachment points of a trusted bundled file: "BEA1", three sizes, then the JSON header.
    private static func header(_ data: Data) throws -> (palette: [String: String], points: Set<String>) {
        let bytes = [UInt8](data.prefix(16))
        try need(bytes.count == 16, "bundled avatar")
        let length = (4..<8).reversed().reduce(0) { $0 << 8 | Int(bytes[$1]) }
        let header = try JSONSerialization.jsonObject(with: data.dropFirst(16).prefix(length)) as? [String: Any]
        guard let palette = header?["palette"] as? [String: String], let points = header?["points"] as? [String: Any]
        else { throw AvatarPackError(reason: "bundled avatar") }
        return (palette, Set(points.keys))
    }
}

private func need(_ ok: Bool, _ reason: String) throws {
    if !ok { throw AvatarPackError(reason: reason) }
}

private func object(_ value: Any?, _ keys: Set<String>) throws -> [String: Any] {
    guard let object = value as? [String: Any], Set(object.keys) == keys else {
        throw AvatarPackError(reason: "unknown or missing fields")
    }
    return object
}

private func array(_ value: Any?, _ count: ClosedRange<Int>) throws -> [Any] {
    guard let array = value as? [Any], count.contains(array.count) else { throw AvatarPackError(reason: "array size") }
    return array
}

private func number(_ value: Any?, _ range: ClosedRange<Double>) throws -> Double {
    guard let number = (value as? Int).map(Double.init) ?? value as? Double, range.contains(number) else {
        throw AvatarPackError(reason: "number outside limits")
    }
    return number
}

private func vector(_ value: Any?, count: Int, _ range: ClosedRange<Double>) throws -> [Double] {
    try array(value, count...count).map { try number($0, range) }
}

private func identifier(_ value: Any?) throws -> String {
    let lower = UInt8(ascii: "a")...UInt8(ascii: "z"), digits = UInt8(ascii: "0")...UInt8(ascii: "9")
    guard let id = value as? String, (1...48).contains(id.utf8.count), lower.contains(id.utf8.first!),
          id.utf8.allSatisfy({ lower.contains($0) || digits.contains($0) || $0 == UInt8(ascii: "-") })
    else { throw AvatarPackError(reason: "invalid identifier") }
    return id
}

/// The named entries of one part list, at most 32, with unique ids that are not the reserved default.
private func parts(_ value: Any?, reserved: String) throws -> [(String, Any)] {
    var seen: Set<String> = [reserved]
    return try array(value, 0...32).map {
        let id = try identifier(($0 as? [String: Any])?["id"])
        try need(seen.insert(id).inserted, "duplicate or reserved part")
        return (id, $0)
    }
}

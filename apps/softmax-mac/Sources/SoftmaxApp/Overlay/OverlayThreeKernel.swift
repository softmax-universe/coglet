import Foundation

/// Data-only helper boundary. This file deliberately does not import JavaScriptCore.
public enum OverlayThreeError: Error, Equatable {
    case invalidGeometry(String)
    case resourceExhausted
    case deadlineExceeded
    case metalUnavailable

    public var wireCode: String {
        switch self {
        case .invalidGeometry: return "invalid_argument"
        case .resourceExhausted: return "resource_exhausted"
        case .deadlineExceeded: return "deadline_exceeded"
        case .metalUnavailable: return "unavailable"
        }
    }
}

public struct OverlayThreePart: Codable, Equatable, Sendable {
    public let part_id: String
    public let primitive: String
    public let vertex_count: Int
    public let index_count: Int
    public let positions: [Float]
    public let normals: [Float]
    public let uvs: [Float]
    public let indices: [UInt32]
    public let label: String?

    public init(part_id: String, primitive: String = "triangles", vertex_count: Int,
                index_count: Int, positions: [Float], normals: [Float], uvs: [Float],
                indices: [UInt32], label: String? = nil) {
        self.part_id = part_id; self.primitive = primitive
        self.vertex_count = vertex_count; self.index_count = index_count
        self.positions = positions; self.normals = normals; self.uvs = uvs
        self.indices = indices; self.label = label
    }
}

public struct OverlayThreeScene: Codable, Equatable, Sendable {
    public let parts: [OverlayThreePart]
    public init(parts: [OverlayThreePart]) { self.parts = parts }
}

public enum OverlayThreeKernel {
    public static let maximumVerticesPerPart = 120_000
    public static let maximumParts = 32
    // Independently bound index amplification and transport allocation as well as vertices.
    public static let maximumIndicesPerPart = 720_000
    public static let maximumWireBytes = 64 * 1024 * 1024

    public static func decode(_ data: Data) throws -> OverlayThreeScene {
        guard data.count <= maximumWireBytes else { throw OverlayThreeError.resourceExhausted }
        // Error replies are deliberately tiny. Do not materialize a second [String: Any]
        // copy of large geometry arrays just to inspect an optional error envelope.
        if data.starts(with: Data("{\"error\":".utf8)) {
            guard data.count <= 1024 else { throw OverlayThreeError.resourceExhausted }
            struct Reply: Decodable {
                struct Failure: Decodable { let code: String }
                let error: Failure
            }
            let code = try JSONDecoder().decode(Reply.self, from: data).error.code
            switch code {
            case "resource_exhausted": throw OverlayThreeError.resourceExhausted
            case "deadline_exceeded": throw OverlayThreeError.deadlineExceeded
            default: throw OverlayThreeError.invalidGeometry("worker rejected geometry")
            }
        }
        let scene = try JSONDecoder().decode(OverlayThreeScene.self, from: data)
        try validate(scene)
        return scene
    }

    /// Must succeed for the entire scene BEFORE any Metal buffer allocation.
    public static func validate(_ scene: OverlayThreeScene) throws {
        guard !scene.parts.isEmpty, scene.parts.count <= maximumParts else {
            throw OverlayThreeError.resourceExhausted
        }
        var ids = Set<String>()
        for p in scene.parts {
            guard !p.part_id.isEmpty, p.part_id.count <= 64,
                  ids.insert(p.part_id).inserted else {
                throw OverlayThreeError.invalidGeometry("part_id")
            }
            guard p.vertex_count > 0, p.vertex_count <= maximumVerticesPerPart,
                  p.index_count > 0, p.index_count <= maximumIndicesPerPart else {
                throw OverlayThreeError.resourceExhausted
            }
            // Count caps precede multiplication: hostile Int.max headers cannot overflow.
            guard p.positions.count == p.vertex_count * 3,
                  p.normals.count == p.vertex_count * 3,
                  p.uvs.count == p.vertex_count * 2,
                  p.indices.count == p.index_count else {
                throw OverlayThreeError.invalidGeometry("buffer lengths")
            }
            guard (p.primitive == "triangles" && p.index_count % 3 == 0) ||
                    (p.primitive == "lines" && p.index_count % 2 == 0) else {
                throw OverlayThreeError.invalidGeometry("primitive")
            }
            guard p.positions.allSatisfy({ $0.isFinite && abs($0) <= 1_000_000 }),
                  p.normals.allSatisfy({ $0.isFinite && abs($0) <= 1 }),
                  p.uvs.allSatisfy({ $0.isFinite }),
                  p.indices.allSatisfy({ $0 < UInt32(p.vertex_count) }) else {
                throw OverlayThreeError.invalidGeometry("nonfinite or out-of-range buffer")
            }
            if let label = p.label, label.isEmpty || label.utf8.count > 1024 {
                throw OverlayThreeError.invalidGeometry("label")
            }
        }
    }
}

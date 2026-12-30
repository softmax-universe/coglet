import Foundation
import Compression
import simd

public enum BearError: Error, CustomStringConvertible {
    case badFile(String), missing(String), metal(String)
    public var description: String {
        switch self {
        case .badFile(let s): return "Not a usable bear file: \(s)"
        case .missing(let s): return "Missing: \(s)"
        case .metal(let s): return "Metal: \(s)"
        }
    }
}

/// The container shared by bear and prop files: "BEA1", three UInt32 sizes, a JSON header, then raw-deflated blobs.
struct Container {
    let header: Data
    let blobs: Data

    init(url: URL) throws {
        let d = try Data(contentsOf: url)
        guard d.count > 16, d.prefix(4) == Data("BEA1".utf8) else { throw BearError.badFile(url.lastPathComponent) }
        func u32(_ o: Int) -> Int { Int(d[o]) | Int(d[o + 1]) << 8 | Int(d[o + 2]) << 16 | Int(d[o + 3]) << 24 }
        let (jn, zn, rn) = (u32(4), u32(8), u32(12))
        guard zn > 0, d.count >= 16 + jn + zn, rn > 0, rn < 256 << 20 else { throw BearError.badFile("truncated \(url.lastPathComponent)") }
        header = d.subdata(in: 16..<16 + jn)
        let z = d.subdata(in: 16 + jn..<16 + jn + zn)
        var out = Data(count: rn)
        let got = out.withUnsafeMutableBytes { o in
            z.withUnsafeBytes { i in
                compression_decode_buffer(o.bindMemory(to: UInt8.self).baseAddress!, rn, i.bindMemory(to: UInt8.self).baseAddress!, zn, nil, COMPRESSION_ZLIB)
            }
        }
        guard got == rn else { throw BearError.badFile("damaged \(url.lastPathComponent)") }
        blobs = out
    }

    func blob(_ range: [Int]?) throws -> Data {
        guard let r = range, r.count == 2, r[0] >= 0, r[1] >= 0, r[0] + r[1] <= blobs.count else { throw BearError.badFile("blob table") }
        return blobs.subdata(in: r[0]..<r[0] + r[1])
    }
}

/// A named place on a bear: which space it lives in, and where, for the screen-right side.
public struct BearPoint: Decodable {
    let space: String
    let at: SIMD3<Double>
    public init(from decoder: Decoder) throws {
        var c = try decoder.unkeyedContainer()
        space = try c.decode(String.self)
        let v = try c.decode([Double].self)
        at = SIMD3(v[0], v[1], v[2])
    }
}

struct Drive: Decodable {   // [channel, axis, gain]
    let channel: String, axis: Int, gain: Double
    init(from decoder: Decoder) throws {
        var c = try decoder.unkeyedContainer()
        channel = try c.decode(String.self); axis = try c.decode(Int.self); gain = try c.decode(Double.self)
    }
}

struct BearHeader: Decodable {
    struct Arm: Decodable { let len, paw: Double; let sh: [Double] }
    struct Rig: Decodable {
        let neck, hc: [Double]; let top, bz: Double; let earR, earL: [Double]; let swing: Double; let foot: [Double]; let arm: Arm
        let headR: [Double]; let headP: Double; let bodyR, muzzleC, muzzleR: [Double]; let fur: Double; let footR, footC: [Double]
    }
    struct Eye: Decodable { let x, z: Double; let r: [Double]; let sink, out, flat, slide, roll, ri, rp: Double; let grid: [Double]; let front: [[[Double]]] }
    struct Brow: Decodable { let h, ang, out, z0, z1: Double; let front: [[[Double]]] }
    struct Mouth: Decodable { let depth, tz: Double }
    struct Cheek: Decodable { let at, n, rot: [Double] }
    struct Camera: Decodable { let headroom, minw: Double }
    struct Look: Decodable { let bgk, ambient, light: Double; let rim, fill: String }
    struct Sway: Decodable { let pivot, rot: [Double]; let parent: String; let drive: [Drive] }
    struct Morph: Decodable { let first, count: Int; let keys: [String] }
    let num: Int, name, personality, kind: String
    let roles, nodes: [String]
    let verts, tex: Int
    let index: [String: [Int]]
    let morph: Morph
    let palette: [String: String], underEye: String
    let points: [String: BearPoint]
    let sway: [Sway], skipProps: [String]
    let rig: Rig, eye: Eye, brow: Brow, arcs: [String: [Double]], mouth: Mouth, cheeks: [Cheek], camera: Camera, look: Look
    let fur: [String: Double]
    let blobs: [String: [Int]]
}

/// One bear: mesh, texture, rig numbers and its own colours. Immutable once loaded, so it can be shared between views.
public final class BearModel {
    let h: BearHeader
    let vertices, indices, morphs, texture: Data
    public var name: String { h.name }
    public var number: Int { h.num }
    public var personality: String { h.personality }

    public init(url: URL) throws {
        let c = try Container(url: url)
        h = try JSONDecoder().decode(BearHeader.self, from: c.header)
        vertices = try c.blob(h.blobs["vertices"]); indices = try c.blob(h.blobs["indices"]); morphs = try c.blob(h.blobs["morph"])
        guard vertices.count == h.verts * 36, h.nodes.count == Rig.nodeCount else { throw BearError.badFile("mesh layout of \(url.lastPathComponent)") }
        // the texture is stored as four planes of left-to-right differences, which compress far better than pixels
        let planes = try c.blob(h.blobs["texture"]), w = h.tex
        guard planes.count == w * w * 4 else { throw BearError.badFile("texture size") }
        var px = Data(count: w * w * 4)
        px.withUnsafeMutableBytes { (o: UnsafeMutableRawBufferPointer) in
            planes.withUnsafeBytes { (i: UnsafeRawBufferPointer) in
                for p in 0..<4 {
                    for y in 0..<w {
                        var a: UInt8 = 0
                        let row = p * w * w + y * w
                        for x in 0..<w { a = a &+ i[row + x]; o[(y * w + x) * 4 + p] = a }
                    }
                }
            }
        }
        texture = px
    }
}

/// The prop meshes, shared by every bear.
public final class BearProps {
    struct Header: Decodable { let palette: [String]; let meshes: [String: [Int]]; let verts: Int; let blobs: [String: [Int]] }
    let h: Header
    let vertices, indices: Data
    public init(url: URL) throws {
        let c = try Container(url: url)
        h = try JSONDecoder().decode(Header.self, from: c.header)
        vertices = try c.blob(h.blobs["vertices"]); indices = try c.blob(h.blobs["indices"])
        guard vertices.count == h.verts * 36 else { throw BearError.badFile("prop mesh layout") }
    }
}

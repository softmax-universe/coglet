// Just enough of Apple's simd for BearKit/Rig.swift to run on Linux (make.sh).
import Foundation
typealias V = SIMD3<Double>
func simd_dot(_ a: V, _ b: V) -> Double { (a * b).sum() }
func simd_dot(_ a: SIMD4<Double>, _ b: SIMD4<Double>) -> Double { (a * b).sum() }
func simd_cross(_ a: V, _ b: V) -> V { V(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x) }
func simd_length(_ a: V) -> Double { simd_dot(a, a).squareRoot() }
func simd_length(_ a: SIMD4<Double>) -> Double { simd_dot(a, a).squareRoot() }
func simd_normalize(_ a: V) -> V { a / simd_length(a) }
func simd_abs(_ a: V) -> V { V(abs(a.x), abs(a.y), abs(a.z)) }
struct simd_double3x3 {
    var columns: (V, V, V)
    init(columns c: (V, V, V)) { columns = c }
    init(_ q: simd_quatd) { columns = (q.act(V(1, 0, 0)), q.act(V(0, 1, 0)), q.act(V(0, 0, 1))) }
    var transpose: simd_double3x3 { let (a, b, c) = columns; return .init(columns: (V(a.x, b.x, c.x), V(a.y, b.y, c.y), V(a.z, b.z, c.z))) }
    static func * (m: simd_double3x3, v: V) -> V { m.columns.0 * v.x + m.columns.1 * v.y + m.columns.2 * v.z }
    static func * (a: simd_double3x3, b: simd_double3x3) -> simd_double3x3 { .init(columns: (a * b.columns.0, a * b.columns.1, a * b.columns.2)) }
}
struct simd_quatd {
    var vector: SIMD4<Double>   // x, y, z, w
    init(vector: SIMD4<Double>) { self.vector = vector }
    init(ix: Double, iy: Double, iz: Double, r: Double) { vector = SIMD4(ix, iy, iz, r) }
    init(angle: Double, axis: V) { vector = SIMD4(axis * sin(angle / 2), cos(angle / 2)) }
    init(_ m: simd_double3x3) {
        let (x, y, z) = m.columns, w = max(0, 1 + x.x + y.y + z.z).squareRoot() / 2
        func s(_ v: Double, _ sign: Double) -> Double { copysign(max(0, v).squareRoot() / 2, sign) }
        if w > 0.1 { vector = SIMD4((y.z - z.y) / (4 * w), (z.x - x.z) / (4 * w), (x.y - y.x) / (4 * w), w); return }
        let qx = s(1 + x.x - y.y - z.z, 1), qy = s(1 - x.x + y.y - z.z, x.y + y.x), qz = s(1 - x.x - y.y + z.z, x.z + z.x)
        vector = SIMD4(qx, qy, qz, w)
    }
    var xyz: V { V(vector.x, vector.y, vector.z) }
    var inverse: simd_quatd { .init(vector: SIMD4(-xyz, vector.w)) }
    func act(_ v: V) -> V { v + 2 * simd_cross(xyz, simd_cross(xyz, v) + vector.w * v) }
    static func * (a: simd_quatd, b: simd_quatd) -> simd_quatd {
        let p = a.vector.w * b.xyz + b.vector.w * a.xyz + simd_cross(a.xyz, b.xyz)
        return .init(vector: SIMD4(p, a.vector.w * b.vector.w - simd_dot(a.xyz, b.xyz)))
    }
}
struct simd_double4x4 {
    var columns: (SIMD4<Double>, SIMD4<Double>, SIMD4<Double>, SIMD4<Double>)
    init(_ a: SIMD4<Double>, _ b: SIMD4<Double>, _ c: SIMD4<Double>, _ d: SIMD4<Double>) { columns = (a, b, c, d) }
    init(diagonal v: SIMD4<Double>) { self.init(SIMD4(v.x, 0, 0, 0), SIMD4(0, v.y, 0, 0), SIMD4(0, 0, v.z, 0), SIMD4(0, 0, 0, v.w)) }
    init(_ q: simd_quatd) {
        let (a, b, c) = simd_double3x3(q).columns
        self.init(SIMD4(a, 0), SIMD4(b, 0), SIMD4(c, 0), SIMD4(0, 0, 0, 1))
    }
    static func * (m: simd_double4x4, v: SIMD4<Double>) -> SIMD4<Double> { m.columns.0 * v.x + m.columns.1 * v.y + m.columns.2 * v.z + m.columns.3 * v.w }
    static func * (a: simd_double4x4, b: simd_double4x4) -> simd_double4x4 { .init(a * b.columns.0, a * b.columns.1, a * b.columns.2, a * b.columns.3) }
}
let matrix_identity_double4x4 = simd_double4x4(diagonal: SIMD4(repeating: 1))

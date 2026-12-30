import Foundation
import simd

typealias V3 = SIMD3<Double>
typealias M4 = simd_double4x4
private let deg = Double.pi / 180
private func T(_ v: V3) -> M4 { M4(SIMD4(1, 0, 0, 0), SIMD4(0, 1, 0, 0), SIMD4(0, 0, 1, 0), SIMD4(v, 1)) }
private func S(_ v: V3) -> M4 { M4(diagonal: SIMD4(v, 1)) }
private func R(_ q: simd_quatd) -> M4 { M4(q) }
private func rx(_ a: Double) -> simd_quatd { simd_quatd(angle: a, axis: V3(1, 0, 0)) }
private func ry(_ a: Double) -> simd_quatd { simd_quatd(angle: a, axis: V3(0, 1, 0)) }
private func rz(_ a: Double) -> simd_quatd { simd_quatd(angle: a, axis: V3(0, 0, 1)) }
private func euler(_ v: V3) -> simd_quatd { rz(v.z) * ry(v.y) * rx(v.x) }   // Blender's XYZ order
private func v3(_ a: [Double]) -> V3 { V3(a[0], a[1], a[2]) }
private func clamp(_ x: Double, _ a: Double, _ b: Double) -> Double { min(b, max(a, x)) }
private func sstep(_ a: Double, _ b: Double, _ x: Double) -> Double { let t = clamp((x - a) / (b - a), 0, 1); return t * t * (3 - 2 * t) }
private func apply(_ m: M4, _ p: V3) -> V3 { let q = m * SIMD4(p, 1); return V3(q.x, q.y, q.z) }

struct ArmPose { var elbowRest = V3.zero, elbow = V3.zero, stretch = 1.0, upper = simd_quatd(angle: 0, axis: V3(0, 0, 1)), lower = simd_quatd(angle: 0, axis: V3(0, 0, 1)) }
struct PropDraw { let mesh: String; let m: M4 }
struct Pose {
    var nodes = [M4](repeating: matrix_identity_double4x4, count: Rig.nodeCount)
    var arms = [ArmPose(), ArmPose()]          // screen right, screen left
    var morph = [Float](repeating: 0, count: 8)
    var balls = [SIMD4<Double>](repeating: .zero, count: 6)   // head, body, paws, feet as spheres, for soft shade
    var props: [PropDraw] = []
    var lift = 0.0, shiftX = 0.0
}

/// Channel values -> node matrices. Mirrors Bear.rig_pose, bake_face and place_eyes in lib/bear.py and node_pose in lib/player.py.
final class Rig {
    // must match NODES in lib/export.py
    static let names = ["world", "body", "head", "earR", "earL", "arm1R", "arm2R", "arm1L", "arm2L", "footR", "footL", "muzzle", "tongue"]
        + ["R", "L"].flatMap { x in ["eye", "ball", "lidU", "lidD", "lashU", "lashD", "glint", "brow", "cheek", "arch", "arcb"].map { $0 + x } } + ["sway0", "sway1"]
    static let nodeCount = 37
    private static let ix = Dictionary(uniqueKeysWithValues: names.enumerated().map { ($1, $0) })
    let b: BearHeader, lib: BearBehaviors
    private let c: [String: Int]
    init(_ b: BearHeader, _ lib: BearBehaviors) { self.b = b; self.lib = lib; c = lib.index }

    private func front(_ side: Int, _ gx: Double, _ gy: Double) -> (V3, V3) {
        let g = b.eye.grid, n = g.count, tab = b.eye.front[side]
        func f(_ v: Double) -> (Int, Double) { let u = clamp((v - g[0]) / (g[1] - g[0]), 0, Double(n) - 1.0001); return (Int(u), u - floor(u)) }
        let (i, a) = f(gx), (j, d) = f(gy)
        func at(_ i: Int, _ j: Int, _ o: Int) -> V3 { let q = tab[j * n + i]; return V3(q[o], q[o + 1], q[o + 2]) }
        func mix(_ o: Int) -> V3 { (at(i, j, o) * (1 - a) + at(i + 1, j, o) * a) * (1 - d) + (at(i, j + 1, o) * (1 - a) + at(i + 1, j + 1, o) * a) * d }
        return (mix(0), simd_normalize(mix(3)))
    }

    func pose(_ out: [Double], props: [(String, Double, Double)]) -> Pose {
        let g = { (n: String) -> Double in self.c[n].map { out[$0] } ?? 0 }   // channels nobody uses yet read as zero
        func q(_ y: Double, _ p: Double, _ t: Double) -> simd_quatd { rz(y * deg) * rx(p * deg) * ry(t * deg) }
        var P = Pose(); let r = b.rig, ix = Self.ix
        func set(_ n: String, _ m: M4) { P.nodes[ix[n]!] = m }
        // body and head: squash keeps volume
        let root = V3(g("b_x"), 0, max(g("b_z"), -0.02)); P.lift = max(0, root.z); P.shiftX = root.x
        let sq = g("b_sq"), w = 1 / max(sq, 0.3).squareRoot(), Wb = q(g("b_yaw"), g("b_pitch"), g("b_tilt")), body = T(root) * R(Wb) * S(V3(w, w, sq))
        let neck = v3(r.neck), hc = v3(r.hc), hs = g("h_sq"), hw = 1 / max(hs, 0.3).squareRoot(), Wh = Wb * q(g("h_yaw"), g("h_pitch"), g("h_tilt")), hp = apply(body, neck + V3(0, -g("h_fwd"), 0))
        let head = T(hp) * R(Wh) * S(V3(hw, hw, hs)) * T(-neck), frame = head * T(hc)
        set("body", body); set("head", head)
        for (i, x) in ["R", "L"].enumerated() {
            let sg = i == 0 ? 1.0 : -1.0, e = g("e" + x), base = v3(i == 0 ? r.earR : r.earL), st = 1 + e * 0.004, k = 1 / st.squareRoot()
            set("ear" + x, T(apply(head, base)) * R(Wh * q(-sg * e * 0.25, -e * 0.35, -sg * e * r.swing)) * S(V3(k, k, st)) * T(-base))
            let f = g("f" + x), fp = v3(r.foot) * V3(sg, 1, 1)
            set("foot" + x, T(root + fp) * R(q(0, -f, sg * f * 0.4)) * T(-fp))
        }
        // paws: place the targets, keep them out of the fur, then bend each arm to reach
        let HR = simd_double3x3(Wh), BR = simd_double3x3(Wb), top = hp + V3(0, 0, r.top - neck.z)
        var t = [V3](repeating: .zero, count: 2)
        for (i, x) in ["R", "L"].enumerated() {
            let sg = i == 0 ? 1.0 : -1.0, wt = clamp(g("a\(x)w"), 0, 1)
            let p = root + BR * V3(sg * g("a\(x)x"), g("a\(x)y"), g("a\(x)z")), h = hp + HR * (V3(sg * g("a\(x)hx"), g("a\(x)hy"), g("a\(x)hz")) + hc - neck)
            t[i] = p + (h - p) * wt; t[i].y -= 0.14 * sin(.pi * wt)
        }
        clear(&t, hp, HR, root, BR)
        let L = r.arm.len / 2
        for (i, x) in ["R", "L"].enumerated() {
            let sg = i == 0 ? 1.0 : -1.0, sh = v3(r.arm.sh) * V3(sg, 1, 1), A = apply(body, sh), d = t[i] - A, D = simd_length(d), st = max(1, D / (2 * L) * 1.001), l = L * st, u = d / max(D, 1e-9)
            var pole = BR * V3(sg * 0.75, 0.1, -0.75); pole = simd_normalize(pole - u * simd_dot(pole, u))
            let co = D > 1e-4 ? clamp(D / (2 * l), -1, 1) : 0, el = A + u * (l * co) + pole * (l * max(0, 1 - co * co).squareRoot())
            let pal = BR * V3(sg * g("p\(x)x"), g("p\(x)y"), g("p\(x)z"))
            func bone(_ a: V3, _ e: V3) -> simd_quatd {   // rest bones lie along x with the palm facing the viewer
                let Y = simd_normalize(e - a), z0 = pal - Y * simd_dot(pal, Y), Z = simd_length(z0) > 1e-3 ? simd_normalize(z0) : pole, X = simd_cross(Y, Z)
                let rest = simd_double3x3(columns: (V3(0, 0, -sg), V3(sg, 0, 0), V3(0, -1, 0)))
                return simd_quatd(simd_double3x3(columns: (X, Y, Z)) * rest.transpose)
            }
            let er = sh + V3(sg * L, 0, 0); var a = ArmPose(elbowRest: er, elbow: el, stretch: st, upper: bone(A, el), lower: bone(el, t[i]))
            if simd_dot(a.upper.vector, a.lower.vector) < 0 { a.lower = simd_quatd(vector: -a.lower.vector) }
            P.arms[i] = a
            let k = 1 / st.squareRoot(); func arm(_ q: simd_quatd) -> M4 { T(el) * R(q) * S(V3(st, k, k)) * T(-er) }
            set("arm1" + x, arm(a.upper)); set("arm2" + x, arm(a.lower))
        }
        // eyes, lids, brows
        let e = b.eye, er = v3(e.r)
        for (i, x) in ["R", "L"].enumerated() {
            let sg = i == 0 ? 1.0 : -1.0, bl0 = clamp(max(g("blink"), g("blink" + x)), 0, 1), hp0 = clamp(g("hap") + g("hap" + x), 0, 1.05), lid0 = clamp(g("lid") + g("lid" + x), 0, 1)
            let shut = clamp(max(g("blink"), g("hap") + g("hap" + x), g("lid") + g("lid" + x) - 0.3), 0, 1), mag = max(0, g("xmag" + x)), gx = g("gx"), gy = g("gy")
            let (p, n) = front(i, gx - sg * 0.9 * g("xeye"), gy), wide = g("wide"), mg = 1 + mag, fl = 1 - e.flat * shut
            var loc = p - n * er.y * e.sink + n * (e.out + 0.035 * shut), sc = V3(er.x * (1 + (wide - 1) * 0.6) * mg, er.y * fl * (1 + (mg - 1) * 0.4), er.z * wide * mg)
            let bl = bl0 * (1 - hp0), lid = max(bl, lid0 * (1 - hp0)), c = sstep(0.7, 0.93, max(bl, hp0)), rn = front(i, 0, 0).1
            loc -= rn * c * (er.y * 0.5 + 0.09 + e.out); sc.y *= 1 - 0.8 * c
            let eye = frame * T(loc) * R(euler(V3(asin(clamp(n.z, -1, 1)) * -0.75, 0, atan2(n.x, -n.y) * 0.75))) * S(sc)
            set("eye" + x, eye); set("ball" + x, eye * R(euler(V3(-gy * e.roll, 0, gx * e.roll))))
            let up = eye * R(rx((-84 + 114 * lid + 48 * hp0) * deg)), dn = eye * R(rx(-(-84 + 54 * max(bl, lid * 0.35) + 118 * hp0) * deg))
            let cl = 0.86 + 0.14 * clamp(max(bl, hp0, lid * 1.5) * 2.2, 0, 1), vis = max(0.001, 1 - 1.4 * max(bl, hp0, lid > 0.5 ? (lid - 0.5) * 2 : 0))
            set("lidU" + x, up); set("lidD" + x, dn); set("lashU" + x, up * S(V3(repeating: cl))); set("lashD" + x, dn * S(V3(repeating: cl))); set("glint" + x, eye * S(V3(repeating: vis)))
            for (nm, on) in [("h", hp0 >= bl), ("b", hp0 < bl)] { let w = max(0.001, on ? c : 0); set("arc\(nm)\(x)", frame * T(v3(b.arcs[nm + x]!)) * S(V3(w > 0.01 ? 0.5 + 0.5 * w : 0.001, w, w))) }
            let bz = clamp((g("br\(x)z") - b.brow.z0) / (b.brow.z1 - b.brow.z0), 0, 0.9999) * Double(b.brow.front[i].count - 1), j = Int(bz), f = bz - Double(j), q0 = b.brow.front[i][j], q1 = b.brow.front[i][j + 1]
            let bp = v3(q0) * (1 - f) + v3(q1) * f, bn = simd_normalize(V3(q0[3], q0[4], q0[5]) * (1 - f) + V3(q1[3], q1[4], q1[5]) * f)
            set("brow" + x, frame * T(bp + bn * (b.brow.h * 0.25 + b.brow.out)) * R(euler(V3(asin(clamp(bn.z, -1, 1)) * -0.8, sg * (b.brow.ang - g("br\(x)a")) * deg, atan2(bn.x, -bn.y) * 0.8))))
        }
        // mouth
        var op = 0.0
        for (i, m) in b.morph.keys.enumerated() { let v = clamp(g("m_" + m), -0.05, 1.1); P.morph[i] = Float(v); op += v * (["open": 1, "wide": 0.55, "grin": 1, "O": 0.55, "oo": 0.1][m] ?? 0) }
        op = clamp(op, 0, 1)
        let ch = g("ch"), mc = v3(r.muzzleC), mr = v3(r.muzzleR), muz = frame * T(mc) * S(V3(1 + 0.05 * ch - 0.03 * op, 1, (1 + 0.08 * op - 0.05 * g("m_oo")) * 0.99 + 0.01)), blep = g("blep")
        set("muzzle", muz * T(-(hc + mc)))
        let tz = b.mouth.tz - (0.1 + 0.2 * op) * mr.z, ts = max(0.2, op, blep), tl = V3(0, -max(0.05, 1 - pow(tz / mr.z, 2)).squareRoot() * mr.y + b.mouth.depth * 0.75 + 0.02, tz) + V3(0, -0.17, -0.075) * blep
        set("tongue", muz * T(tl) * S(V3(repeating: ts)))
        for (i, x) in ["R", "L"].enumerated() where i < b.cheeks.count {
            let k = b.cheeks[i]; set("cheek" + x, frame * T(v3(k.at) + V3(0, 0, 0.05 * (ch - 0.25)) + v3(k.n) * 0.02 * (ch - 0.25)) * R(euler(v3(k.rot))) * S(V3(repeating: 1 + 0.18 * (ch - 0.25))))
        }
        for (i, s) in b.sway.enumerated() {
            let p = v3(s.pivot), rest = simd_quatd(ix: s.rot[1], iy: s.rot[2], iz: s.rot[3], r: s.rot[0]); var a = V3.zero
            for d in s.drive { a[d.axis] += g(d.channel) * d.gain * deg }
            set("sway\(i)", P.nodes[ix[s.parent]!] * T(p) * R(rest * euler(a) * rest.inverse) * T(-p))
        }
        let fc = v3(r.footC), pr = r.arm.paw * 1.1
        P.balls = [SIMD4(apply(frame, .zero), (r.headR[0] + r.headR[2]) / 2 * 0.97), SIMD4(apply(body, V3(0, 0, r.bz)), (r.bodyR[0] + r.bodyR[2]) / 2 * 0.95), SIMD4(t[0], pr), SIMD4(t[1], pr),
                   SIMD4(root + fc, r.footR[0] * 1.05), SIMD4(root + fc * V3(-1, 1, 1), r.footR[0] * 1.05)]
        for (name, vis, tau) in props { place(name, vis, tau, g, body, frame, top, &P) }
        return P
    }

    /// Pushes paw centres out of the head, muzzle, tummy and each other.
    private func clear(_ t: inout [V3], _ hp: V3, _ HR: simd_double3x3, _ bp: V3, _ BR: simd_double3x3) {
        let r = b.rig, pr = r.arm.paw, f = r.fur * 0.5, hc = v3(r.hc) - v3(r.neck)
        func out(_ P: V3, _ c: V3, _ rad: V3, _ p: Double, _ a: Double) -> V3 {
            let q = P - c, s = simd_abs(q / (rad * a + V3(repeating: pr * 0.8 + f))), d = pow(pow(s.x, p) + pow(s.y, p) + pow(s.z, p), 1 / p)
            return d < 1 ? c + q / max(d, 1e-6) : P
        }
        for i in 0..<2 {
            var p = HR.transpose * (t[i] - hp) - hc
            p = out(p, .zero, v3(r.headR), r.headP, 0.97); p = out(p, v3(r.muzzleC), v3(r.muzzleR), 2, 0.95)
            p = BR.transpose * (HR * (p + hc) + hp - bp); p = out(p, V3(0, 0, r.bz), v3(r.bodyR), 2.2, 0.86); t[i] = BR * p + bp
        }
        let d = t[0] - t[1], n = simd_length(d), w = 1.72 * pr
        if n < w { let k = d / max(n, 1e-6) * (w - n) / 2; t[0] += k; t[1] -= k }
    }

    private func place(_ name: String, _ vis: Double, _ tau: Double, _ g: (String) -> Double, _ body: M4, _ frame: M4, _ top: V3, _ P: inout Pose) {
        guard let nodes = lib.f.props[name]?.nodes else { return }
        var made: [M4] = []
        for n in nodes {
            guard let pt = b.points[n.pt] else { return }
            let root = n.up == nil
            var p = V3(n.at[0] + (n.centre == nil ? pt.at.x : 0), n.at[1] + pt.at.y, n.at[2] + pt.at.z), rot = n.rot.map(v3) ?? .zero, s = n.scl ?? 1, sx = 1.0, add = V3.zero, addr = V3.zero, adds = 0.0
            func bump(_ k: String, _ v: Double) { switch k { case "x": add.x += v; case "y": add.y += v; case "z": add.z += v; case "rx": addr.x += v; case "ry": addr.y += v; case "rz": addr.z += v; default: adds += v } }
            var tt = tau
            if n.tick != nil { let u = tau * 1.5, f = min(1, (u - floor(u)) * 2.2); tt = (floor(u) + f * f * (3 - 2 * f)) / 1.5 }
            for o in n.osc ?? [] { bump(o.g, o.a * sin(2 * .pi * o.hz * tau + o.ph)) }
            for q in n.chan ?? [] { bump(q.g, g(q.channel) * (q.gain ?? b.eye.x)) }
            if let q = n.spin { rot += v3(q) * 360 * tt }
            if let o = n.orbit {
                let w = -2 * .pi * (o[2] * tau + o[3]), f = o.count > 5 ? o[5] : 0
                p += V3(o[0] * cos(w), -o[1] * sin(w) * (f == 0 ? 1 : 0.3), f == 0 ? -o[4] * sin(w) : f * sin(w))
            }
            if let f = n.flow {
                var u = tau / f.per + f.ph; u -= floor(u)
                p += v3(f.to) * (f.arc == nil ? u : 1 - (1 - u) * (1 - u)); p.x += f.sway[0] * sin(2 * .pi * f.sway[1] * u)
                if let a = f.arc { p.z += a * 4 * u * (1 - u) - 1.6 * max(0, u - 0.5) }
                s *= (f.grow[0] + (f.grow[1] - f.grow[0]) * u) * min(1, u * 7) * min(1, (1 - u) * 5)
            }
            if let k = n.keys {
                var u = (tau + (k.ph ?? 0)).truncatingRemainder(dividingBy: k.per); if u < 0 { u += k.per }
                var v = 0.0
                for (a, z) in zip(k.s, k.s.dropFirst()) where a[0] <= u && u <= z[0] { v = a[1] + (z[1] - a[1]) * (u - a[0]) / max(z[0] - a[0], 1e-6) }
                if k.axis == "x" { sx = max(v, 0.001) } else { s *= v }
            }
            if root { s *= vis }
            if let d = n.pop { let x = clamp((tau - d) / 0.32, 0, 1) - 1; s *= 1 + 3.2 * x * x * x + 2.2 * x * x }
            s = max(1e-4, s * (1 + adds))
            var S3 = V3(s * sx * (n.len ?? 1), s, s)
            if n.pt == "headc" { S3 = V3(s * (b.rig.headR[0] + 0.1), s, s * (b.rig.headR[2] + 0.14)) }
            if sx <= 0.0011 { S3 = V3(repeating: 1e-4) }
            let parent: M4
            if let u = n.up { parent = made[u] } else {
                switch pt.space {
                case "head": parent = frame
                case "body": parent = body
                case "top": parent = T(top)
                case "pawR": let a = P.arms[0]; parent = P.nodes[Self.ix["arm2R"]!] * T(a.elbowRest + V3(b.rig.arm.len / 2, 0, 0))
                default: parent = matrix_identity_double4x4
                }
            }
            let m = parent * T(p + add) * R(euler((rot + addr) * deg)) * S(S3)
            made.append(m)
            if min(S3.x, S3.y) > 2e-3, simd_length(m.columns.1) > 2e-3 { P.props.append(PropDraw(mesh: n.mesh, m: m)) }
        }
    }
}

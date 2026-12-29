import Foundation
import simd

/// Turns behaviour names into channel values. Mirrors lib/player.py step for step: 240 steps a second, step targets, springs, layered waves.
public final class BearPlayer {
    final class Track {
        let b: BearBehaviors.Behavior, gain: Double
        var keys: [(Int, [Double], [Double])] = []
        let waves: [(Int, BearBehaviors.Wave)]
        init(_ b: BearBehaviors.Behavior, _ lib: BearBehaviors, _ pts: [String: BearPoint], _ k: Double) {
            self.b = b; gain = k
            var c: [Int: ([Double], [Double])] = [:]
            for (n, v) in b.keys ?? [:] {
                guard let i = lib.index[n] else { continue }
                let r = lib.f.channels[i].rest, g = BearPlayer.scaled(n) ? k : (n.hasPrefix("m_") || n.hasPrefix("hap")) ? min(1, k) : 1
                c[i] = (v.map(\.t), v.map { r + ($0.v - r) * g })
            }
            for (x, v) in b.arms ?? [:] {
                for q in v {
                    guard let p = pts[q.point] else { continue }
                    let h = p.space == "head", a = p.at + q.d, s = h ? "h" : ""
                    for (n, w) in [("a\(x)\(s)x", a.x), ("a\(x)\(s)y", a.y), ("a\(x)\(s)z", a.z), ("a\(x)w", h ? 1 : 0), ("p\(x)x", q.palm.x), ("p\(x)y", q.palm.y), ("p\(x)z", q.palm.z)] {
                        let i = lib.index[n]!
                        c[i, default: ([], [])].0.append(q.t); c[i]!.1.append(w)
                    }
                }
            }
            keys = c.map { ($0.key, $0.value.0, $0.value.1) }
            waves = (b.waves ?? []).compactMap { w in lib.index[w.channel].map { ($0, w) } }
        }
        func at(_ T: [Double], _ V: [Double], _ t: Double) -> Double? {
            var j = -1
            while j + 1 < T.count, T[j + 1] <= t + 1e-9 { j += 1 }
            return j >= 0 ? V[j] : b.loop ? V.last : nil
        }
        func extra(_ t: Double, _ w: Double, _ add: inout [Double], _ blink: (Int, Int, Int)) {
            for (i, q) in waves {
                var e = 1.0
                if let a = q.t0, let z = q.t1 { e = max(0, min(1, (t - a) / 0.25)) * max(0, min(1, (z - t) / 0.25)) }
                e = e * e * (3 - 2 * e)
                add[i] += w * q.amp * gain * e * sin(2 * .pi * q.hz * (t - (q.t0 ?? 0)) + q.phase)
            }
            for s in b.blinks ?? [] {
                let u = t - s
                if u > 0, u < 0.3 { let v = w * (u < 0.08 ? u / 0.08 : u < 0.14 ? 1 : (0.3 - u) / 0.16); add[blink.0] += v; add[blink.1] -= 0.12 * v; add[blink.2] -= 0.12 * v }
            }
        }
    }
    final class Layer { let tr: Track; var t = 0.0, w = 0.0, on = true, once = false; init(_ t: Track) { tr = t } }

    static func scaled(_ c: String) -> Bool { c.hasPrefix("b_") || c.hasPrefix("h_") || c.hasPrefix("br") || ["eL", "eR", "fL", "fR", "ch", "wide"].contains(c) }
    static let dt = 1.0 / 240, smooth = 0.028, fade = 0.22

    public let library: BearBehaviors
    let pts: [String: BearPoint], num: Int, skip: Set<String>
    let rest: [Double], K: [SIMD3<Double>]
    var y, yd, s1, s2: [Double]
    private(set) var out: [Double]
    private(set) var T = 0.0
    private var layers: [Layer] = [], base: Layer!, over: Layer?
    private var seq: (BearBehaviors.Behavior, Int, Double)?, seqt = 0.0
    private var vis: [String: SIMD3<Double>] = [:]
    private var talk = 0.0, look = SIMD2<Double>.zero, carry = 0.0
    private var cache: [String: Track] = [:]
    private let mouths: [(Int, String)], breath: [(Int, Double, Double)], blinkIx: (Int, Int, Int)
    private let iPitch, iSq, iGx, iGy, iYaw: Int

    /// Loudness of the voice being played, 0...1. nil = no live voice; behaviours that speak then use a built-in track.
    public var level: Double?
    /// Where to look, each -1...1, x to screen right and y up. Added on top of what the behaviour does. nil = no target.
    public var gaze: SIMD2<Double>?
    public private(set) var baseName = "idle"
    /// The one-shot now playing, if any.
    public var playing: String? { over?.tr.b.name }

    init(_ lib: BearBehaviors, points: [String: BearPoint], num: Int, skip: Set<String>, base: String = "idle") {
        library = lib; pts = points; self.num = num; self.skip = skip
        let C = lib.f.channels, ix = lib.index
        var r = C.map(\.rest)
        for x in ["R", "L"] {
            for (k, p) in [("", points["rest"]!.at), ("h", points["chin"]!.at)] { for (i, q) in ["x", "y", "z"].enumerated() { r[ix["a\(x)\(k)\(q)"]!] = p[i] } }
            for (i, q) in ["x", "y", "z"].enumerated() { r[ix["p\(x)\(q)"]!] = [0, -0.2, -1][i] }
        }
        rest = r; y = r; s1 = r; s2 = r; out = r; yd = r.map { _ in 0 }
        K = C.map { SIMD3($0.damp / (.pi * $0.hz), 1 / pow(2 * .pi * $0.hz, 2), $0.antic * $0.damp / (2 * .pi * $0.hz)) }
        mouths = C.enumerated().filter { $1.name.hasPrefix("m_") }.map { ($0, String($1.name.dropFirst(2))) }
        breath = [(ix["b_sq"]!, 0.012, 0), (ix["h_pitch"]!, 0.8, -1), (ix["eL"]!, 1.5, -1.6), (ix["eR"]!, 1.5, -1.6)]
        blinkIx = (ix["blink"]!, ix["brLz"]!, ix["brRz"]!); iPitch = ix["h_pitch"]!; iSq = ix["b_sq"]!; iGx = ix["gx"]!; iGy = ix["gy"]!; iYaw = ix["h_yaw"]!
        setBase(base)
    }
    private func start(_ b: BearBehaviors.Behavior, _ k: Double) -> Layer {
        let id = "\(b.name)|\(k)", t = cache[id] ?? Track(b, library, pts, k); cache[id] = t
        let l = Layer(t); layers.append(l); return l
    }
    /// The state the bear is in until told otherwise. Loops; blends from whatever it was doing.
    public func setBase(_ name: String, intensity k: Double = 1) {
        let d = library.find(name, bear: num); baseName = d.name
        base?.on = false
        if let s = d.steps { seq = (d, 0, k); base = start(library.find(s[0].name, bear: num), k) } else { seq = nil; base = start(d, k) }
        seqt = 0
    }
    /// Plays a behaviour once over the base, then returns to it. Interrupts any other one-shot.
    public func play(_ name: String, intensity k: Double = 1) { over?.on = false; over = start(library.find(name, bear: num), k); over?.once = true }
    /// Ends a one-shot early.
    public func stop() { over?.on = false; over = nil }

    /// Moves time on. Long gaps (a sleeping window) are capped at a quarter of a second.
    public func advance(_ seconds: Double) {
        carry += max(0, min(seconds, 0.25))
        while carry >= Self.dt - 1e-9 { carry -= Self.dt; step() }
    }
    /// One 1/240 s step and the raw channel values, for checks.
    public func stepOnce() { step() }
    public var values: [Double] { out }
    func step() {
        let dt = Self.dt; T += dt
        if let (d, i0, k) = seq {
            seqt += dt
            if seqt >= d.steps![i0].seconds - 1e-9 { let i = (i0 + 1) % d.steps!.count; seqt = 0; seq = (d, i, k); base.on = false; base = start(library.find(d.steps![i].name, bear: num), k) }
        }
        for q in layers { q.t += dt; q.w = q.on ? min(1, q.w + dt / Self.fade) : q.w - dt / Self.fade }
        layers.removeAll { $0.w <= 0 }
        for q in layers where !q.once && q.tr.b.loop && q.t >= q.tr.b.length - 1e-9 { q.t -= q.tr.b.length }
        if let o = over, o.t >= o.tr.b.length - 1e-9 { o.on = false; over = nil }
        var X = rest, add = [Double](repeating: 0, count: rest.count), want: [String: Bool] = [:]
        for q in [base, over] {
            guard let q else { continue }
            for (i, T, V) in q.tr.keys { if let v = q.tr.at(T, V, q.t) { X[i] = v } }
            for p in q.tr.b.props ?? [] { want[p.name] = want[p.name] == true || (p.from <= q.t && (p.to == nil || q.t < p.to!)) }
        }
        for q in layers { q.tr.extra(q.t, q.w * q.w * (3 - 2 * q.w), &add, blinkIx) }
        for (i, a, ph) in breath { add[i] += a * sin(2 * .pi * library.f.breath * T + ph) }
        // voice on top of whatever the face is doing
        let sp = [over, base].compactMap { $0 }.first { $0.tr.b.speech == true }, t = sp?.t ?? T, TR = library.f.speech
        let snd = TR.track[Int(t / TR.slot + 1e-6) % TR.track.count]
        var a = snd.amount
        if let l = level { a = l * (0.55 + 0.45 * a) }
        talk += ((level != nil || sp != nil ? 1 : 0) - talk) * min(1, dt * 12)
        if talk > 0.001 {
            for (i, m) in mouths { X[i] = X[i] * (1 - talk * (m == "grin" ? 0.65 : 1)) + talk * (m == snd.mouth ? a : 0) }
            let v = talk * (level.map { min(1, $0 * 1.6) } ?? 1), w = 2 * Double.pi / 7.8
            add[iPitch] += 2.2 * v * sin(13 * w * t); add[iSq] += 0.008 * v * sin(13 * w * t + 1)
            let br = 0.22 * v * sin(5 * w * t); add[blinkIx.1] += br; add[blinkIx.2] += br
        }
        let g = gaze ?? .zero; look += (g - look) * min(1, dt * 9)   // not in player.py: Blender clips have nobody to look at
        if look != .zero { X[iGx] = max(-1.2, min(1.2, X[iGx] + look.x)); X[iGy] = max(-1.2, min(1.2, X[iGy] + look.y)); X[iYaw] += 7 * look.x; X[iPitch] -= 5 * look.y }
        let k = min(1, dt / Self.smooth)
        for i in X.indices {
            s1[i] += (X[i] - s1[i]) * k
            let o = s2[i]; s2[i] += (s1[i] - o) * k
            let xd = (s2[i] - o) / dt
            y[i] += dt * yd[i]; yd[i] += dt * (s2[i] + K[i].z * xd - y[i] - K[i].x * yd[i]) / K[i].y
            out[i] = y[i] + add[i]
        }
        for n in Set(want.keys).union(vis.keys) {
            var v = vis[n] ?? .zero
            let on = want[n] == true, f = on ? 3.0 : 4.5, z = on ? 0.5 : 1.0
            v.x += dt * v.y; v.y += dt * ((on ? 1 : 0) - v.x - z / (.pi * f) * v.y) * pow(2 * .pi * f, 2)
            v.z = on || v.x > 0.02 ? v.z + dt : 0
            if !on, abs(v.x) < 1e-5, abs(v.y) < 1e-5 { vis[n] = nil } else { vis[n] = v }
        }
    }
    /// Visible props: name -> (size 0...1, seconds since it appeared).
    var props: [(String, Double, Double)] { vis.filter { $1.x > 0.004 && !skip.contains($0) }.map { ($0, max(0, $1.x), $1.z) } }
    subscript(_ c: String) -> Double { out[library.index[c]!] }
}

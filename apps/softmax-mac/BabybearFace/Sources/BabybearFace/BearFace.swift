import CoreGraphics
import Foundation
import SwiftUI

// Native port of lib/bear-face/bearface.js (the Baby Bear face rig) for watchOS, which has no WebKit.
// Same 360x360 design space, palette, deterministic noise and expressions.json replay as the JS.

public enum BearPalette {
    public static func hex(_ v: UInt32, _ a: Double = 1) -> Color {
        Color(.sRGB, red: Double((v >> 16) & 0xff) / 255, green: Double((v >> 8) & 0xff) / 255,
              blue: Double(v & 0xff) / 255, opacity: a)
    }
    /// Parses "#rrggbb" (the only form expressions.json uses); anything else is the default ring pink.
    public static func parse(_ s: String) -> Color {
        var t = s.trimmingCharacters(in: .whitespaces)
        if t.hasPrefix("#") { t.removeFirst() }
        if t.count == 3 { t = t.map { "\($0)\($0)" }.joined() }
        guard t.count == 6, let v = UInt32(t, radix: 16) else { return hex(0xff3d9a) }
        return hex(v)
    }

    public static let bg0: UInt32 = 0x241a2e, bg1: UInt32 = 0x0c0911
    public static let fur: UInt32 = 0xb27a4c, furHi: UInt32 = 0xc9935f
    public static let furLo = hex(0x8f5d37), ear = hex(0xf2b8a8), muzzle = hex(0xf3d9b5), nose = hex(0x3b2418)
    public static let ink = hex(0x2b1a12), brow = hex(0x6b4428), blush = hex(0xff7aa8), mouth = hex(0x7a2e2a)
    public static let tongue = hex(0xff8a9a), white = hex(0xffffff), heart = hex(0xff4f8b), star = hex(0xffd166)
    public static let tear = hex(0x7cc8ff), vein = hex(0xff4d4d), fx = hex(0xfff3e0), antenna = hex(0xd9cfc5)
    public static let cover = hex(0x3f6fb5), coverLo = hex(0x2c4f86), page = hex(0xfbf3e0), pageLine = hex(0xc9b99a)
    public static let starEdge = hex(0xe09a20), blushLine = hex(0xff4f8b), tongueLine = hex(0xe0607a)
    public static let bubbleFill = Color(.sRGB, red: 170 / 255, green: 220 / 255, blue: 1, opacity: 0.35)
    public static let bubbleEdge = hex(0xcfeaff), sweatHi = hex(0xe6f5ff)
    public static let gleam80 = Color(.sRGB, red: 1, green: 1, blue: 1, opacity: 0.8)
    public static let gleam55 = Color(.sRGB, red: 1, green: 1, blue: 1, opacity: 0.55)

    // Native SwiftUI gradients: a Canvas that calls withCGContext (CoreGraphics) drew a black screen on a real
    // Apple Watch (Series 6) while the simulator and the app-switcher snapshot showed the bear.
    public static let bgGradient = Gradient(colors: [hex(bg0), hex(bg1)])
    public static let headGradient = Gradient(colors: [hex(furHi), hex(fur)])
}

/// One frame's parameters (BearFace.DEFAULTS plus the pose()-computed t/time/dur). Pose v2 (design §1) adds the
/// sq/yaw/earDrop/glow/paw channels; shared channels keep the v1 units (rot and ears in degrees, gaze in px).
public struct BearPose {
    public init() {}
    public var hx = 0.0, hy = 0.0, rot = 0.0, sx = 1.0, sy = 1.0, earL = 0.0, earR = 0.0
    public var eyeL = "open", eyeR = "open"
    public var openL = 1.0, openR = 1.0, eyeSize = 1.0, gx = 0.0, gy = 0.0, sparkle = 1.0
    public var lid = 0.0, lidAng = 0.0, browOp = 0.0, browY = 0.0, browAng = 0.0, browLY = 0.0, browRY = 0.0
    public var mouth = "shape", mx = 0.0, mw = 24.0, mo = 0.0, mc = 0.6, tongue = 0.0, talk = 0.0
    public var blush = 0.35, ring = BearPalette.hex(0xff3d9a), ringOp = 0.18, fx: [String] = []
    public var blink = 1.0, breathe = 1.0, spin = 0.0
    public var sq = 0.0, yaw = 0.0, earDrop = 0.0, glow = 0.0, paw = 0.0, pawX = 62.0, pawY = 0.0, life = 1.0
    public var ringHex = "#ff3d9a"
    public var t = 0.0, time = 0.0, dur = 1.0

    /// Head scale after squash (sx*(1-0.6sq), sy*(1+sq)).
    public var scaleX: Double { sx * (1 - 0.6 * sq) }
    public var scaleY: Double { sy * (1 + sq) }
    /// Contract names (design §1) for the v1 mouth channels: mOpen = mo, mSmile = mc, mWide = mw / 24.
    public var mOpen: Double { mo }
    public var mSmile: Double { mc }
    public var mWide: Double { mw / 24 }
    public var rotRadians: Double { rot * .pi / 180 }

    public static let numeric: [String: WritableKeyPath<BearPose, Double>] = [
        "hx": \.hx, "hy": \.hy, "rot": \.rot, "sx": \.sx, "sy": \.sy, "earL": \.earL, "earR": \.earR,
        "openL": \.openL, "openR": \.openR, "eyeSize": \.eyeSize, "gx": \.gx, "gy": \.gy, "sparkle": \.sparkle,
        "lid": \.lid, "lidAng": \.lidAng, "browOp": \.browOp, "browY": \.browY, "browAng": \.browAng,
        "browLY": \.browLY, "browRY": \.browRY, "mx": \.mx, "mw": \.mw, "mo": \.mo, "mc": \.mc,
        "tongue": \.tongue, "talk": \.talk, "blush": \.blush, "ringOp": \.ringOp, "blink": \.blink,
        "breathe": \.breathe, "spin": \.spin,
        "sq": \.sq, "yaw": \.yaw, "earDrop": \.earDrop, "glow": \.glow, "paw": \.paw, "pawX": \.pawX, "pawY": \.pawY,
        "life": \.life,
    ]
    /// Blended numerics (JS blend: every numeric key except t/time; dur included).
    public static let blended: [WritableKeyPath<BearPose, Double>] = Array(numeric.values) + [\.dur]

    public var isFinite: Bool {
        BearPose.blended.allSatisfy { self[keyPath: $0].isFinite } && t.isFinite && time.isFinite
    }

    public mutating func set(_ key: String, _ value: Any) {
        if let k = BearPose.numeric[key], let n = value as? NSNumber { self[keyPath: k] = n.doubleValue; return }
        guard let s = value as? String else { return }
        switch key {
        case "eyeL": eyeL = s
        case "eyeR": eyeR = s
        case "mouth": mouth = s
        case "ring": ring = BearPalette.parse(s); ringHex = s.lowercased()
        default: break
        }
    }
}

public enum BearEase: String {
    case lin, io, out, `in`, back, step
    public func callAsFunction(_ t: Double) -> Double {
        switch self {
        case .lin: return t
        case .io: return 0.5 - 0.5 * cos(.pi * t)
        case .out: return 1 - (1 - t) * (1 - t)
        case .in: return t * t
        case .back:
            let s = 1.70158, u = t - 1
            return u * u * ((s + 1) * u + s) + 1
        case .step: return t < 1 ? 0 : 1
        }
    }
}

public struct BearTrack {
    public var key: String
    public var times: [Double]
    public var values: [Double]
    public var eases: [BearEase]
    public var strings: [String]?

    init?(key: String, raw: Any) {
        guard let rows = raw as? [[Any]], !rows.isEmpty else { return nil }
        self.key = key
        times = []; values = []; eases = []
        let isString = rows[0].count > 1 && rows[0][1] is String
        var strs: [String] = []
        for r in rows {
            guard r.count >= 2, let t = (r[0] as? NSNumber)?.doubleValue else { return nil }
            times.append(t)
            if isString {
                strs.append(r[1] as? String ?? "")
                values.append(0)
            } else {
                values.append((r[1] as? NSNumber)?.doubleValue ?? 0)
            }
            eases.append(r.count > 2 ? BearEase(rawValue: r[2] as? String ?? "") ?? .io : .io)
        }
        strings = isString ? strs : nil
    }

    public func sampleString(_ t: Double) -> String {
        guard let s = strings else { return "" }
        var v = s[0]
        for i in times.indices where t >= times[i] { v = s[i] }
        return v
    }

    public func sample(_ t: Double) -> Double {
        if t <= times[0] { return values[0] }
        for i in 1..<times.count {
            let t1 = times[i]
            if t <= t1 {
                let t0 = times[i - 1], v0 = values[i - 1], v1 = values[i]
                let u = t1 == t0 ? 1 : (t - t0) / (t1 - t0)
                return v0 + (v1 - v0) * eases[i](u)
            }
        }
        return values[values.count - 1]
    }

    public func apply(_ p: inout BearPose, _ t: Double) {
        if strings != nil { p.set(key, sampleString(t)) }
        else if let k = BearPose.numeric[key] { p[keyPath: k] = sample(t) }
    }
}

/// One `waves` term: a * fn(w * time + phase) * exp(-decay * time), added on top of pose/tracks.
public struct BearWave {
    public var key: String
    public var fn: String
    public var a = 0.0, w = 0.0, phase = 0.0, decay = 0.0

    init?(key: String, raw: Any) {
        guard let r = raw as? [Any], let fn = r.first as? String else { return nil }
        let n = r.dropFirst().map { ($0 as? NSNumber)?.doubleValue ?? 0 }
        self.key = key; self.fn = fn
        if n.count > 0 { a = n[0] }
        if n.count > 1 { w = n[1] }
        if n.count > 2 { phase = n[2] }
        if n.count > 3 { decay = n[3] }
    }

    public func value(_ time: Double, level: Double) -> Double {
        let x = w * time + phase
        let v: Double
        switch fn {
        case "sin": v = sin(x)
        case "cos": v = cos(x)
        case "abs": v = abs(sin(x))
        case "pos": v = max(0, sin(x))
        case "noise": v = BearFaceRig.noise(x) * 2 - 1
        case "level": v = level
        default: v = 1
        }
        return a * v * (decay != 0 ? exp(-decay * time) : 1)
    }
}

public struct BearExpression {
    public var name: String
    public var dur: Double
    public var base: BearPose
    public var tracks: [BearTrack]
    public var waves: [BearWave]
    public var fx: [String]

    /// `raw` is one expressions.json entry; its `v2` block (if any) replaces the v1 dur/pose/tracks/waves/fx.
    public init(name: String, raw entry: [String: Any]) {
        var raw = entry
        if let v2 = entry["v2"] as? [String: Any] { for (k, v) in v2 { raw[k] = v } }
        self.name = name
        dur = (raw["dur"] as? NSNumber)?.doubleValue ?? 0
        var b = BearPose()
        if let pose = raw["pose"] as? [String: Any] { for (k, v) in pose { b.set(k, v) } }
        base = b
        tracks = ((raw["tracks"] as? [String: Any]) ?? [:]).sorted { $0.key < $1.key }
            .compactMap { BearTrack(key: $0.key, raw: $0.value) }
        waves = ((raw["waves"] as? [String: Any]) ?? [:]).sorted { $0.key < $1.key }
            .flatMap { kv in ((kv.value as? [Any]) ?? []).compactMap { BearWave(key: kv.key, raw: $0) } }
        fx = raw["fx"] as? [String] ?? []
    }
}

public struct BearLibrary {
    public var expressions: [String: BearExpression] = [:]
    public var fallbacks: [String: [String]] = [:]
    /// One-shot durations (`_beats`): a beat plays once, then the player returns to its state.
    public var beats: [String: Double] = [:]
    /// Contract names that map to another key (`_aliases`, e.g. sleep -> sleeping).
    public var aliases: [String: String] = [:]
    // feature: face.idle-antics
    /// Beats the player may play on its own while it holds idle (`_idle_antics`), in file order.
    public var idleAntics: [String] = []

    public init(json: [String: Any]) {
        for (k, v) in json where !k.hasPrefix("_") {
            if let d = v as? [String: Any] { expressions[k] = BearExpression(name: k, raw: d) }
        }
        fallbacks = json["_fallbacks"] as? [String: [String]] ?? [:]
        beats = ((json["_beats"] as? [String: Any]) ?? [:]).compactMapValues { ($0 as? NSNumber)?.doubleValue }
        aliases = json["_aliases"] as? [String: String] ?? [:]
        idleAntics = (json["_idle_antics"] as? [String] ?? []).filter { expressions[$0] != nil }
    }

    public static let shared = BearLibrary(json: BearFaceData.load())
    public static let blank = BearExpression(name: "idle", raw: [:])

    /// The expression itself, else its first available `_fallbacks` alternative, else idle.
    public func resolve(_ name: String) -> BearExpression {
        let name = aliases[name] ?? name
        if let e = expressions[name] { return e }
        for alt in fallbacks[name] ?? [] { if let e = expressions[alt] { return e } }
        return expressions["idle"] ?? BearLibrary.blank
    }
}

public enum BearFaceRig {
    public static let headCX = 180.0, headCY = 192.0, headK = 0.8
    public static let localFX: Set<String> = ["tear", "streams", "bubble", "blushlines", "sweat", "tongueout", "antenna", "book", "popsicle"]

    // Deterministic hash noise so every port produces the same blink/talk timing.
    public static func hash(_ n: Double) -> Double { let s = sin(n * 127.1 + 311.7) * 43758.5453; return s - floor(s) }
    public static func noise(_ x: Double) -> Double {
        let i = floor(x), f = x - i, u = f * f * (3 - 2 * f)
        return hash(i) * (1 - u) + hash(i + 1) * u
    }

    /// `time` = seconds since the face started; `clock` = the player's clock for the life layer (blink, breathing,
    /// saccades, ear flicks) so it does not restart on every switch. Without a clock both are the face time (v1).
    public static func pose(_ e: BearExpression, _ time: Double, _ level: Double?, clock: Double? = nil) -> BearPose {
        var p = e.base
        let t = e.dur != 0 ? time.truncatingRemainder(dividingBy: e.dur) : time
        let c = clock ?? time
        for tr in e.tracks { tr.apply(&p, t) }
        let l = level ?? max(0, noise(time * 9) * 1.2 - 0.15) * (noise(time * 1.3 + 7) > 0.25 ? 1 : 0.1)
        for w in e.waves { if let k = BearPose.numeric[w.key] { p[keyPath: k] += w.value(time, level: l) } }
        p.fx = e.fx
        p.t = t; p.time = time; p.dur = e.dur != 0 ? e.dur : 1
        if p.breathe != 0 { p.sy *= 1 + 0.012 * sin(c * 2 * .pi / 4) }
        if p.blink != 0 {
            let period = 3.8, k = floor(c / period), local = c - k * period - hash(k) * 1.6
            let b = local > 0 && local < 0.16 ? sin(.pi * local / 0.16) : 0
            p.openL *= 1 - b; p.openR *= 1 - b
        }
        // Explicit playback amplitude remains authoritative during mood/reaction overlays.
        if let level, level > 0 { p.talk = max(1, p.talk); p.mouth = "shape" }
        if p.talk != 0 {
            p.mo = max(p.mo, min(1, l) * p.talk)
            p.mw += 6 * l * p.talk
        }
        if p.life != 0 { life(&p, c) }
        return p
    }

    /// Life layer: micro saccades (a small gaze hold that jumps every 1.4 s) and, once per ~9 s window, one ear flick.
    static func life(_ p: inout BearPose, _ c: Double) {
        let sp = 1.4, sk = floor(c / sp), step = min(1, (c - sk * sp) / 0.05)
        func ox(_ k: Double) -> Double { (hash(k * 3.1 + 5) * 2 - 1) * 1.2 }
        func oy(_ k: Double) -> Double { (hash(k * 7.7 + 1) * 2 - 1) * 0.8 }
        p.gx += ox(sk - 1) + (ox(sk) - ox(sk - 1)) * step
        p.gy += oy(sk - 1) + (oy(sk) - oy(sk - 1)) * step
        let fp = 9.0, fk = floor(c / fp), fl = c - fk * fp - hash(fk + 40) * 6
        if fl > 0 && fl < 0.35 && p.earDrop < 0.5 {
            let e = sin(.pi * fl / 0.35) * 10
            if hash(fk + 80) < 0.5 { p.earL += e } else { p.earR -= e }
        }
    }

    public static func blend(_ a: BearPose, _ b: BearPose, _ u: Double) -> BearPose {
        var out = b
        for k in BearPose.blended { out[keyPath: k] = a[keyPath: k] + (b[keyPath: k] - a[keyPath: k]) * u }
        if u < 0.5 { out.eyeL = a.eyeL; out.eyeR = a.eyeR; out.mouth = a.mouth }
        let squash = sin(.pi * u)
        out.openL *= 1 - 0.85 * squash; out.openR *= 1 - 0.85 * squash
        return out
    }

    // MARK: - drawing primitives

    @inline(__always) public static func P(_ x: Double, _ y: Double) -> CGPoint { CGPoint(x: x, y: y) }

    public static func ellipse(_ x: Double, _ y: Double, _ rx: Double, _ ry: Double, _ rot: Double = 0) -> Path {
        let rx = max(0.1, rx), ry = max(0.1, ry)
        let p = Path(ellipseIn: CGRect(x: -rx, y: -ry, width: 2 * rx, height: 2 * ry))
        return p.applying(CGAffineTransform(rotationAngle: rot).concatenating(CGAffineTransform(translationX: x, y: y)))
    }
    public static func ell(_ g: GraphicsContext, _ x: Double, _ y: Double, _ rx: Double, _ ry: Double, _ c: Color, _ rot: Double = 0) {
        g.fill(ellipse(x, y, rx, ry, rot), with: .color(c))
    }
    public static func stroke(_ g: GraphicsContext, _ w: Double, _ c: Color, _ build: (inout Path) -> Void) {
        var p = Path(); build(&p)
        g.stroke(p, with: .color(c), style: StrokeStyle(lineWidth: w, lineCap: .round, lineJoin: .round))
    }
    public static func heartPath(_ x: Double, _ y: Double, _ s: Double) -> Path {
        var p = Path()
        p.move(to: P(x, y + s * 0.9))
        p.addCurve(to: P(x, y - s * 0.45), control1: P(x - s * 1.6, y - s * 0.1), control2: P(x - s * 0.8, y - s * 1.3))
        p.addCurve(to: P(x, y + s * 0.9), control1: P(x + s * 0.8, y - s * 1.3), control2: P(x + s * 1.6, y - s * 0.1))
        return p
    }
    public static func starPath(_ x: Double, _ y: Double, _ r: Double, _ inner: Double, _ pts: Int, _ rot: Double) -> Path {
        var p = Path()
        for i in 0..<(pts * 2) {
            let a = rot + Double(i) * .pi / Double(pts) - .pi / 2, rr = i % 2 == 1 ? r * inner : r
            let q = P(x + cos(a) * rr, y + sin(a) * rr)
            if i == 0 { p.move(to: q) } else { p.addLine(to: q) }
        }
        p.closeSubpath()
        return p
    }
    /// Canvas2D arc(): anticlockwise=false sweeps increasing angles (clockwise on a y-down screen).
    public static func arc(_ p: inout Path, _ x: Double, _ y: Double, _ r: Double, _ a0: Double, _ a1: Double, ccw: Bool = false) {
        p.addArc(center: P(x, y), radius: r, startAngle: .radians(a0), endAngle: .radians(a1), clockwise: ccw)
    }
    /// Canvas2D createRadialGradient(c0, r0, c1, r1) approximated with one centre (SwiftUI shading has no two-circle
    /// form): centred on the highlight c0, reaching r1 + |c1 - c0| so the far edge still ends on the last stop.
    /// Pure GraphicsContext (no withCGContext / CoreGraphics), which renders on the watch's GPU path.
    public static func radial(_ g: GraphicsContext, clip: Path, _ grad: Gradient,
                       _ c0: CGPoint, _ r0: Double, _ c1: CGPoint, _ r1: Double) {
        let reach = r1 + hypot(Double(c1.x - c0.x), Double(c1.y - c0.y))
        g.fill(clip, with: .radialGradient(grad, center: c0, startRadius: r0, endRadius: reach))
    }

    // MARK: - features

    public static func drawEye(_ g0: GraphicsContext, _ p: BearPose, left: Bool) {
        var g = g0
        let sgn: Double = left ? -1 : 1
        let mode = left ? p.eyeL : p.eyeR
        let open = max(0, min(1.3, left ? p.openL : p.openR))
        let s = p.eyeSize
        let x = sgn * 48 + p.gx * 0.9, y = -8 + p.gy * 0.9
        let C = BearPalette.self
        if p.lid > 0.01 && (mode == "open" || mode == "wide") {
            // upper lid = half-plane cut, slanted toward the nose for angry (lidAng>0) or outward for sad (<0)
            let a = sgn * -p.lidAng * .pi / 180
            let r = Path(CGRect(x: -60, y: -18 * s + 36 * s * p.lid, width: 120, height: 80))
            g.clip(to: r.applying(CGAffineTransform(rotationAngle: a).concatenating(CGAffineTransform(translationX: x, y: y))))
        }
        func closedArc(_ dir: Double) {
            stroke(g, 6, C.ink) { $0.move(to: P(x - 14 * s, y + 2)); $0.addQuadCurve(to: P(x + 14 * s, y + 2), control: P(x, y + 2 + dir * 12 * s)) }
        }
        switch mode {
        case "open", "wide":
            if open < 0.14 { closedArc(1); break }
            if mode == "wide" {
                ell(g, x, y, 19 * s, 21 * s * open, C.white)
                ell(g, x + p.gx * 0.5, y + p.gy * 0.5, 9.5 * s, 10.5 * s * open, C.ink)
                if p.sparkle != 0 { ell(g, x + p.gx * 0.5 - 3, y + p.gy * 0.5 - 3.5 * open, 2.6, 2.6 * open, C.white) }
            } else {
                ell(g, x, y, 17.5 * s, 20.5 * s * open, C.ink)
                if p.sparkle != 0 {
                    let k = p.sparkle
                    ell(g, x - 5.5 * s, y - 8 * s * open, 6.4 * s * k, 6.4 * s * open * k, C.white)
                    ell(g, x + 6.5 * s, y + 7 * s * open, 3 * s * k, 3 * s * open * k, C.white)
                }
            }
        case "happy":
            stroke(g, 6.5, C.ink) { $0.move(to: P(x - 14 * s, y + 6)); $0.addQuadCurve(to: P(x + 14 * s, y + 6), control: P(x, y - 16 * s)) }
        case "closed":
            closedArc(1)
        case "sad":
            stroke(g, 6, C.ink) { $0.move(to: P(x - 14 * s, y - 2)); $0.addQuadCurve(to: P(x + 14 * s, y - 2), control: P(x, y + 8 * s)) }
            stroke(g, 4, C.ink) { $0.move(to: P(x - sgn * 10, y - 10)); $0.addLine(to: P(x + sgn * 6, y - 14)) }
        case "squint":
            let d = -sgn
            stroke(g, 6.5, C.ink) {
                $0.move(to: P(x - d * 11 * s, y - 11 * s)); $0.addLine(to: P(x + d * 9 * s, y)); $0.addLine(to: P(x - d * 11 * s, y + 11 * s))
            }
        case "heart":
            let pulse = 1 + 0.12 * sin(p.time * 2 * .pi * 1.6)
            g.fill(heartPath(x, y + 2, 20 * s * pulse), with: .color(C.heart))
            ell(g, x - 6 * s, y - 6 * s, 3.5, 3, C.gleam80)
        case "star":
            let pulse = 1 + 0.1 * sin(p.time * 2 * .pi * 2)
            let path = starPath(x, y, 22 * s * pulse, 0.45, 5, p.time * 1.5 * sgn)
            g.fill(path, with: .color(C.star))
            g.stroke(path, with: .color(C.starEdge), style: StrokeStyle(lineWidth: 2.5, lineCap: .round, lineJoin: .round))
        case "spiral":
            let a0 = p.time * 6 * sgn
            stroke(g, 4, C.ink) { path in
                for i in 0...60 {
                    let a = a0 + Double(i) * 0.32, r = 1 + Double(i) * 0.27 * s
                    let q = P(x + cos(a) * r, y + sin(a) * r)
                    if i == 0 { path.move(to: q) } else { path.addLine(to: q) }
                }
            }
        case "x":
            let d = 10 * s
            stroke(g, 6, C.ink) {
                $0.move(to: P(x - d, y - d)); $0.addLine(to: P(x + d, y + d))
                $0.move(to: P(x + d, y - d)); $0.addLine(to: P(x - d, y + d))
            }
        case "wink":
            stroke(g, 6.5, C.ink) { $0.move(to: P(x - 14 * s, y)); $0.addQuadCurve(to: P(x + 14 * s, y), control: P(x, y - 12 * s)) }
            stroke(g, 4, C.ink) { $0.move(to: P(x + sgn * 13 * s, y)); $0.addLine(to: P(x + sgn * 19 * s, y - 5)) }
        default:
            break
        }
    }

    public static func drawBrows(_ g0: GraphicsContext, _ p: BearPose) {
        if p.browOp < 0.01 { return }
        var g = g0
        g.opacity = min(1, p.browOp)
        for sgn in [-1.0, 1.0] {
            let x = sgn * 48 + p.gx * 0.5, y = -42 + p.browY + (sgn < 0 ? p.browLY : p.browRY)
            let a = sgn * p.browAng * .pi / 180
            let dx = cos(a) * 13, dy = sin(a) * 13
            stroke(g, 7, BearPalette.brow) { $0.move(to: P(x - dx, y - dy)); $0.addLine(to: P(x + dx, y + dy)) }
        }
    }

    public static func drawMouth(_ g: GraphicsContext, _ p: BearPose) {
        let C = BearPalette.self
        let x = p.mx, y = 50.0, w = p.mw, o = max(0, p.mo), c = p.mc
        if p.mouth == "w" {
            let k = 6 + 3 * c
            stroke(g, 4.5, C.ink) {
                $0.move(to: P(x - 15, y - 4)); $0.addQuadCurve(to: P(x, y - 3), control: P(x - 7.5, y + k))
                $0.addQuadCurve(to: P(x + 15, y - 4), control: P(x + 7.5, y + k))
            }
            return
        }
        if p.mouth == "wavy" {
            stroke(g, 4.5, C.ink) { path in
                for i in 0...24 {
                    let u = Double(i) / 24, xx = x - w / 2 + u * w, yy = y + sin(u * .pi * 4 + p.time * 10) * 3.2
                    if i == 0 { path.move(to: P(xx, yy)) } else { path.addLine(to: P(xx, yy)) }
                }
            }
            return
        }
        if o < 0.06 {
            stroke(g, 4.5, C.ink) { $0.move(to: P(x - w / 2, y)); $0.addQuadCurve(to: P(x + w / 2, y), control: P(x, y + c * 16)) }
            return
        }
        // Open mouth: smile curve on top; a rounded bottom whose depth tracks openness.
        let H = 34 * o, top = (1 - max(0, c)) * H * 0.55 - min(0, c) * 10, smileDip = max(0, c) * 6
        let half = w / 2
        var m = Path()
        m.move(to: P(x - half, y))
        m.addCurve(to: P(x + half, y), control1: P(x - half * 0.6, y - top + smileDip), control2: P(x + half * 0.6, y - top + smileDip))
        m.addCurve(to: P(x - half, y), control1: P(x + half * 1.05, y + H * 1.25), control2: P(x - half * 1.05, y + H * 1.25))
        m.closeSubpath()
        g.fill(m, with: .color(C.mouth))
        g.stroke(m, with: .color(C.ink), style: StrokeStyle(lineWidth: 4, lineCap: .round, lineJoin: .round))
        if p.tongue > 0.01 && o > 0.25 {
            var t = g
            t.clip(to: m)
            ell(t, x, y + H * 0.95, half * 0.75, H * 0.45 * p.tongue + 2, C.tongue)
        }
    }

    // MARK: - named effects (phase-driven so they loop seamlessly within the expression duration)

    public static func drawFX(_ name: String, _ g0: GraphicsContext, _ p: BearPose) {
        let C = BearPalette.self
        let cx = headCX, cy = headCY
        var g = g0
        switch name {
        case "sparkles":
            for (x, y, ph) in [(-140.0, -120.0, 0.0), (145, -110, 0.33), (150, 40, 0.66), (-150, 30, 0.5)] {
                let u = (p.time * 0.8 + ph).truncatingRemainder(dividingBy: 1), s = sin(u * .pi) * 15
                if s < 0.5 { continue }
                g.fill(starPath(cx + x, cy + y, s, 0.3, 4, 0), with: .color(C.star))
            }
        case "hearts":
            for i in 0..<3 {
                let u = (p.time * 0.45 + Double(i) / 3).truncatingRemainder(dividingBy: 1), side: Double = i % 2 == 1 ? 1 : -1
                let x = cx + side * (110 + 10 * sin(u * 9)), y = cy - 40 - u * 120
                var h = g0; h.opacity = sin(u * .pi)
                h.fill(heartPath(x, y, 10 + 4 * (1 - u)), with: .color(C.heart))
            }
        case "dots":
            let u = (p.time / 1.6).truncatingRemainder(dividingBy: 1)
            for (i, d) in [(112.0, -112.0, 6.0), (132, -140, 9), (150, -172, 13)].enumerated() {
                let on = min(1, max(0, u * 4 - Double(i)))
                if on > 0 { var h = g0; h.opacity = on; ell(h, cx + d.0, cy + d.1, d.2 * on, d.2 * on, C.fx) }
            }
        case "tear":
            let u = p.t / p.dur
            let x = -50 + p.gx, y = -2 + u * 70
            g.opacity = u < 0.85 ? 1 : (1 - u) / 0.15
            var path = Path()
            path.move(to: P(x, y - 10)); path.addQuadCurve(to: P(x, y + 6), control: P(x + 8, y + 2))
            path.addQuadCurve(to: P(x, y - 10), control: P(x - 8, y + 2))
            g.fill(path, with: .color(C.tear))
        case "streams":
            g.opacity = 0.85
            for sgn in [-1.0, 1.0] {
                stroke(g, 9, C.tear) { path in
                    for i in 0...12 {
                        let fi = Double(i)
                        let yy = -4 + fi * 7, xx = sgn * (50 + fi * 2.2) + sin(fi * 0.9 - p.time * 14) * 2
                        if i == 0 { path.move(to: P(xx, yy)) } else { path.addLine(to: P(xx, yy)) }
                    }
                }
            }
        case "vein":
            let s = 1 + 0.18 * max(0, sin(p.time * 2 * .pi * 2.2))
            let vx = cx + 90, vy = cy - 112
            for i in 0..<4 {
                let a = Double(i) * .pi / 2 + .pi / 4
                let ox = cos(a) * 9 * s, oy = sin(a) * 9 * s
                stroke(g, 5, C.vein) {
                    $0.move(to: P(vx + ox + cos(a - 1.2) * 9 * s, vy + oy + sin(a - 1.2) * 9 * s))
                    $0.addQuadCurve(to: P(vx + ox + cos(a + 1.2) * 9 * s, vy + oy + sin(a + 1.2) * 9 * s),
                                    control: P(vx + ox * 0.4, vy + oy * 0.4))
                }
            }
        case "zzz":
            for i in 0..<3 {
                let u = (p.time * 0.35 + Double(i) / 3).truncatingRemainder(dividingBy: 1), s = 7 + u * 9
                let x = cx + 90 + u * 45 + sin(u * 6) * 6, y = cy - 100 - u * 70
                var h = g0; h.opacity = sin(u * .pi)
                stroke(h, 3.5, C.fx) {
                    $0.move(to: P(x - s, y - s)); $0.addLine(to: P(x + s, y - s)); $0.addLine(to: P(x - s, y + s)); $0.addLine(to: P(x + s, y + s))
                }
            }
        case "bubble":
            let r = 5 + 9 * (0.5 + 0.5 * sin(p.time * 2 * .pi / 4))
            g.opacity = 0.75
            let b = ellipse(14 + r * 0.6, 22 + r * 0.2, r, r)
            g.fill(b, with: .color(C.bubbleFill))
            g.stroke(b, with: .color(C.bubbleEdge), lineWidth: 2)
            ell(g, 14 + r * 0.3, 22 - r * 0.2, r * 0.22, r * 0.15, C.white)
        case "question":
            let bob = sin(p.time * 2 * .pi * 0.8) * 5
            g.translateBy(x: cx + 136, y: cy - 150 + bob)
            g.rotate(by: .radians(0.25 + sin(p.time * 2) * 0.08))
            stroke(g, 7, C.star) { arc(&$0, 0, -8, 12, .pi * 1.05, .pi * 2.35); $0.addQuadCurve(to: P(0, 12), control: P(0, 2)) }
            ell(g, 0, 26, 4.5, 4.5, C.star)
        case "exclaim":
            let back = BearEase.back
            let u = min(1, p.t / 0.25), s = back(u)
            if s <= 0 { return }
            g.translateBy(x: cx + 132, y: cy - 150)
            g.scaleBy(x: s, y: s)
            g.rotate(by: .radians(0.2))
            stroke(g, 9, C.star) { $0.move(to: P(0, -24)); $0.addLine(to: P(0, 6)) }
            ell(g, 0, 20, 5, 5, C.star)
        case "blushlines":
            for sgn in [-1.0, 1.0] {
                for i in 0..<3 {
                    let x = sgn * 78 + Double(i - 1) * 9, y = 22.0
                    stroke(g, 2.5, C.blushLine) { $0.move(to: P(x + 3, y - 5)); $0.addLine(to: P(x - 3, y + 5)) }
                }
            }
        case "orbit":
            for i in 0..<3 {
                let a = p.time * 3 + Double(i) * 2 * .pi / 3
                g.fill(starPath(cx + cos(a) * 80, cy - 118 + sin(a) * 18, 9, 0.45, 5, a), with: .color(C.star))
            }
        case "sweat":
            let u = (p.time * 0.6).truncatingRemainder(dividingBy: 1), x = 78.0, y = -78 + u * 26
            g.opacity = u < 0.8 ? 1 : (1 - u) / 0.2
            var path = Path()
            path.move(to: P(x, y - 13)); path.addQuadCurve(to: P(x, y + 7), control: P(x + 10, y + 3))
            path.addQuadCurve(to: P(x, y - 13), control: P(x - 10, y + 3))
            g.fill(path, with: .color(C.tear))
            ell(g, x - 3, y + 1, 2, 3, C.sweatHi)
        case "halo":
            // Disconnected: a little angel ring that floats over the tilted head and bobs.
            let a = p.rot * .pi / 180, bob = sin(p.time * 2 * .pi / 2) * 4
            let x = cx + p.hx + sin(a) * 165, y = cy + p.hy - cos(a) * 165 + bob
            g.opacity = 0.9
            g.stroke(ellipse(x, y, 46, 11, a), with: .color(C.star), style: StrokeStyle(lineWidth: 7, lineCap: .round, lineJoin: .round))
        case "tongueout":
            // Tongue flopped out of the corner of the mouth, swinging from its root.
            let a = 0.22 * sin(p.time * 2 * .pi / 2)
            g.translateBy(x: p.mx + 6, y: 54)
            g.rotate(by: .radians(a))
            var path = Path()
            path.move(to: P(-8, 0)); path.addLine(to: P(-8, 13))
            arc(&path, 0, 13, 8, .pi, 0, ccw: true)
            path.addLine(to: P(8, 0)); path.closeSubpath()
            g.fill(path, with: .color(C.tongue))
            g.stroke(path, with: .color(C.ink), style: StrokeStyle(lineWidth: 3, lineCap: .round, lineJoin: .round))
            stroke(g, 2, C.tongueLine) { $0.move(to: P(0, 4)); $0.addLine(to: P(0, 13)) }
        case "antenna":
            // Updating: a little antenna on top of the head that sways, its tip blinking out radio waves.
            let sway = 9 * sin(p.time * 2 * .pi / 1.2), tx = sway, ty = -158.0
            stroke(g, 5, C.antenna) { $0.move(to: P(0, -104)); $0.addQuadCurve(to: P(tx, ty), control: P(-sway * 0.4, -134)) }
            ell(g, 0, -104, 13, 6, C.furLo)
            for i in 0..<2 {
                let u = (p.time / 1.2 + Double(i) / 2).truncatingRemainder(dividingBy: 1), r = 16 + u * 22
                var h = g0; h.opacity = sin(u * .pi) * 0.9
                stroke(h, 3.5, C.star) { arc(&$0, tx, ty, r, -0.3 * .pi, 0.3 * .pi) }
                stroke(h, 3.5, C.star) { arc(&$0, tx, ty, r, 0.7 * .pi, 1.3 * .pi) }
            }
            let glow = max(0, 1 - (p.time / 1.2).truncatingRemainder(dividingBy: 1) * 2.5)
            if glow > 0 { var h = g0; h.opacity = 0.35 * glow; ell(h, tx, ty, 9 + 8 * glow, 9 + 8 * glow, C.star) }
            ell(g, tx, ty, 8, 8, C.star)
            ell(g, tx - 2.5, ty - 2.5, 2.5, 2.5, C.white)
        case "book":
            // Listening but not engaging: the bear reads a book held up under its nose, turning a page now and then.
            func page(_ sgn: Double, _ inset: Double) -> Path {
                var q = Path()
                q.move(to: P(0, 60)); q.addQuadCurve(to: P(sgn * (76 - inset), 52 + inset), control: P(sgn * 36, 48 + inset))
                q.addLine(to: P(sgn * (76 - inset), 106 - inset)); q.addQuadCurve(to: P(0, 110), control: P(sgn * 36, 100 - inset))
                q.closeSubpath()
                return q
            }
            for sgn in [-1.0, 1.0] {
                var cover = Path()
                cover.move(to: P(0, 58)); cover.addLine(to: P(sgn * 82, 48)); cover.addLine(to: P(sgn * 82, 112)); cover.addLine(to: P(0, 116))
                cover.closeSubpath()
                g.fill(cover, with: .color(C.cover))
                g.fill(page(sgn, 0), with: .color(C.page))
                for i in 0..<4 {
                    let y = 66 + Double(i) * 10
                    stroke(g, 2.5, C.pageLine) {
                        $0.move(to: P(sgn * 14, y + 1)); $0.addQuadCurve(to: P(sgn * (i == 3 ? 48 : 64), y - 2), control: P(sgn * 38, y - 4))
                    }
                }
            }
            stroke(g, 3, C.coverLo) { $0.move(to: P(0, 60)); $0.addLine(to: P(0, 112)) }
            // page turn: the right page lifts over the spine to the left
            let u = (p.t - 3.1) / 0.6
            if u > 0 && u < 1 {
                let w = 74 * cos(.pi * u), lift = 10 * sin(.pi * u)
                var q = Path()
                q.move(to: P(0, 60)); q.addQuadCurve(to: P(w, 52 - lift), control: P(w / 2, 48 - lift)); q.addLine(to: P(w, 106 - lift))
                q.addQuadCurve(to: P(0, 110), control: P(w / 2, 100 - lift)); q.closeSubpath()
                g.fill(q, with: .color(C.page))
                g.stroke(q, with: .color(C.pageLine), style: StrokeStyle(lineWidth: 2, lineCap: .round, lineJoin: .round))
            }
            for sgn in [-1.0, 1.0] { ell(g, sgn * 78, 98, 15, 13, C.furLo) }
        case "popsicle":
            // Quiet (Text only): a popsicle held at the mouth, nudging in for a lick every 2.4 s.
            let push = 5 * pow(max(0, sin(p.time * 2 * .pi / 2.4)), 2)
            g.translateBy(x: 6 - push * 0.5, y: 46 - push * 0.9)
            g.rotate(by: .radians(-0.85))
            g.scaleBy(x: 1.25, y: 1.25)
            let ink = StrokeStyle(lineWidth: 2.5, lineCap: .round, lineJoin: .round)
            let stick = Path(CGRect(x: -4.5, y: 52, width: 9, height: 28))
            g.fill(stick, with: .color(BearPalette.hex(0xe9c99b)))
            g.stroke(stick, with: .color(C.ink), style: ink)
            var body = Path()
            body.move(to: P(-15, 56)); body.addLine(to: P(-15, 15)); arc(&body, 0, 15, 15, .pi, 0, ccw: false)
            body.addLine(to: P(15, 56)); body.closeSubpath()
            g.fill(body, with: .color(BearPalette.hex(0xff6f91)))
            g.fill(Path(CGRect(x: -15, y: 36, width: 30, height: 20)), with: .color(BearPalette.hex(0xffc15e)))
            g.stroke(body, with: .color(C.ink), style: StrokeStyle(lineWidth: 3, lineCap: .round, lineJoin: .round))
            stroke(g, 3, .white.opacity(0.7)) { $0.move(to: P(-8, 12)); $0.addLine(to: P(-8, 30)) }
            ell(g, 11, 3, 5, 4, C.muzzle)
            let d = (p.time * 0.8).truncatingRemainder(dividingBy: 1)
            ell(g, 9, 58 + d * 14, 3.2 * (1 - d * 0.4), 4.2 * (1 - d * 0.4), BearPalette.hex(0xff6f91))
        case "notes":
            for i in 0..<2 {
                let u = (p.time * 0.5 + Double(i) / 2).truncatingRemainder(dividingBy: 1)
                let x = cx + (i == 1 ? 120 : -125) + sin(u * 8) * 8, y = cy - 60 - u * 90
                var h = g0; h.opacity = sin(u * .pi)
                ell(h, x, y, 7, 5.5, C.fx, -0.4)
                stroke(h, 3, C.fx) { $0.move(to: P(x + 6, y - 2)); $0.addLine(to: P(x + 6, y - 26)); $0.addLine(to: P(x + 16, y - 20)) }
            }
        default:
            break
        }
    }

    // MARK: - frame

    /// Draws one frame into `g`, with the 360x360 design space scaled to `size` points: the v2 Plush bear
    /// (BearPlush.swift). Native SwiftUI drawing only, so it is also the Watch renderer.
    public static func draw(_ g0: GraphicsContext, _ p: BearPose, size: Double = 360, plan: BearScenePlan? = nil, backdrop: Bool = true) {
        drawPlush(g0, p, size: size, plan: plan, backdrop: backdrop)
    }
}

/// The face state machine (bearface.js Machine): a continuous state, one-shot beats that return to it after their
/// `_beats` duration, and a 0.22 s cross-fade on every switch (eye shapes flip halfway).
public final class BearFacePlayer {
    public static let blendSeconds = 0.22
    public let library: BearLibrary
    public private(set) var base = "idle"
    private var cur: BearExpression?
    private var prev: BearExpression?
    private var start = 0.0, prevStart = 0.0, switchAt = -1.0
    private var beatEnd: Double?
    private var requested: String?

    // feature: face.idle-antics
    /// While on, holding `idle` with no beat playing plays one of `library.idleAntics` every `anticGap` seconds
    /// (a fresh draw each time), never the same one twice in a row. Off by default: stills and the parity golden
    /// see the plain machine; BearFaceView turns it on while the face is visible and Reduce Motion is off.
    public var antics = false {
        didSet { if !antics { nextAntic = nil } }
    }
    public static let anticGap: ClosedRange<Double> = 15...35
    /// 0..<1 draws for the gap and the pick; tests inject a fixed sequence.
    public var random: () -> Double = { Double.random(in: 0..<1) }
    public private(set) var lastAntic: String?
    private var nextAntic: Double?
    /// The beat playing now is an idle antic (a state change cuts it).
    public private(set) var inAntic = false

    public init(library: BearLibrary = .shared) { self.library = library }

    /// When the next idle antic is due (nil: not idle, off, or a beat is playing).
    public var nextAnticAt: Double? { nextAntic }

    private func gap() -> Double {
        let g = Self.anticGap
        return g.lowerBound + (g.upperBound - g.lowerBound) * min(max(random(), 0), 0.999_999)
    }

    private func pickAntic() -> String? {
        let choices = library.idleAntics.filter { $0 != lastAntic }
        let pool = choices.isEmpty ? library.idleAntics : choices
        guard !pool.isEmpty else { return nil }
        return pool[min(pool.count - 1, Int(min(max(random(), 0), 0.999_999) * Double(pool.count)))]
    }

    /// Schedules and fires idle antics; called at the top of every frame. Leaving idle, a beat (an antic or any
    /// other) or turning antics off clears the schedule, so the next gap counts from when the bear settles again.
    private func tickAntics(_ now: Double) {
        guard antics, base == "idle", beatEnd == nil, !library.idleAntics.isEmpty else { nextAntic = nil; return }
        guard let due = nextAntic else { nextAntic = now + gap(); return }
        guard now >= due, let name = pickAntic() else { return }
        lastAntic = name
        nextAntic = nil
        beat(name, now: now)
        inAntic = true
    }

    /// The face on screen now (after aliases and fallbacks).
    public var showing: String? { cur?.name }
    public var inBeat: Bool { beatEnd != nil }

    private func go(_ name: String, _ now: Double) {
        let e = library.resolve(name)
        if let c = cur { prev = c; prevStart = start; switchAt = now }
        cur = e; start = now
    }

    /// Hold a continuous state. During a beat the new state starts when the beat ends; an idle antic is cut short
    /// instead, so the bear never finishes a yawn while someone is talking to it.
    public func set(state: String, now: Double) {
        if inAntic && state != base { beatEnd = nil; inAntic = false }
        if state == base && cur != nil && beatEnd == nil { return }
        base = state
        if beatEnd == nil { go(state, now) }
    }

    /// Play a one-shot (perk, yes, time, lights, oops, question, poke, ...), then return to the state.
    public func beat(_ name: String, now: Double) {
        let e = library.resolve(name)
        let dur = library.beats[name] ?? library.beats[e.name] ?? (e.dur > 0 ? e.dur : 1)
        go(name, now)
        beatEnd = now + dur
        inAntic = false
    }

    public func frame(now: Double, level: Double?) -> BearPose {
        if let end = beatEnd, now >= end { beatEnd = nil; inAntic = false; go(base, now) }
        tickAntics(now)
        if cur == nil { go(base, now) }
        var p = BearFaceRig.pose(cur!, now - start, level, clock: now)
        if let pr = prev, now - switchAt < Self.blendSeconds {
            p = BearFaceRig.blend(BearFaceRig.pose(pr, now - prevStart, level, clock: now), p, (now - switchAt) / Self.blendSeconds)
        }
        return p
    }

    /// v1 API (BearFaceView): `name` is the state to hold; a change switches to it.
    public func frame(_ name: String, now: Double, level: Double?) -> BearPose {
        if name != requested { requested = name; set(state: name, now: now) }
        return frame(now: now, level: level)
    }
}
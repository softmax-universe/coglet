import CoreGraphics
import Foundation
import SwiftUI

// Native port of lib/bear-face/bearface.js (the Baby Bear face rig) for watchOS, which has no WebKit.
// Same 360x360 design space, palette, deterministic noise and expressions.json replay as the JS.
public enum BearFaceRig {
    public static let headCX = 180.0, headCY = 192.0, headK = 0.8
    public static let localFX: Set<String> = ["tear", "streams", "bubble", "blushlines", "sweat", "tongueout", "antenna", "book", "popsicle", "headwrap"]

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

    // MARK: - frame

    /// Draws one frame into `g`, with the 360x360 design space scaled to `size` points: the v2 Plush bear
    /// (BearPlush.swift). Native SwiftUI drawing only, so it is also the Watch renderer.
    public static func draw(_ g0: GraphicsContext, _ p: BearPose, size: Double = 360, plan: BearScenePlan? = nil, backdrop: Bool = true) {
        drawPlush(g0, p, size: size, plan: plan, backdrop: backdrop)
    }
}

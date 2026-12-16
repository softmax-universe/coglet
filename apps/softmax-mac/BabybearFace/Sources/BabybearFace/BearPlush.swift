import CoreGraphics
import Foundation
import SwiftUI

// Bear face v2 "Plush": the 2D rig rebuilt with volume (soft key light, rim and bounce light, scalloped fuzzy edge),
// squash/stretch, ears that drop and spring, glossy eyes and the v2 fx. Port of plush.js + draw2d.js in
// docs/plans/assets/2026-10-17-bear-face-v2/. Native SwiftUI drawing only (no withCGContext: it drew black on a
// real Apple Watch), so the same code runs on iPhone, Mac and Watch.
//
// BearPose keeps the v1 units (degrees, gaze in px). `BearShot` converts once per frame to the board's units.

/// One frame in the units of the v2 board (pose.js): radians, gaze -1...1, brow offsets in px.
public struct BearShot: Equatable {
    public var hx = 0.0, hy = 0.0, rot = 0.0, yaw = 0.0, scaleX = 1.0, scaleY = 1.0
    /// Ear rotation in radians as drawn on screen (left ear negative = outward), plus the 0...1 droop.
    public var earL = 0.0, earR = 0.0, earDrop = 0.0
    public var eyeL = "open", eyeR = "open", openL = 1.0, openR = 1.0, eyeSize = 1.0
    public var gx = 0.0, gy = 0.0, sparkle = 1.0, lid = 0.0, lidAng = 0.0
    /// Brow opacity, rotation (radians, mirrored per side) and vertical offsets in px.
    public var browOp = 0.0, browRot = 0.0, browL = 0.0, browR = 0.0
    public var mouth = "shape", mx = 0.0, mOpen = 0.0, mSmile = 0.6, mWide = 1.0, tongue = 0.0
    public var blush = 0.35, glow = 0.0, paw = 0.0, pawX = 62.0, pawY = 0.0
    public var time = 0.0, t = 0.0, dur = 1.0, fx: [String] = []

    public init() {}

    public init(_ p: BearPose) {
        hx = p.hx; hy = p.hy; rot = p.rotRadians; yaw = max(-0.4, min(0.4, p.yaw))
        scaleX = p.scaleX; scaleY = p.scaleY
        earL = p.earL * .pi / 180; earR = p.earR * .pi / 180; earDrop = max(0, min(1, p.earDrop))
        eyeL = p.eyeL; eyeR = p.eyeR; openL = p.openL; openR = p.openR; eyeSize = p.eyeSize
        gx = p.gx / 6; gy = p.gy / 6; sparkle = p.sparkle; lid = p.lid; lidAng = p.lidAng
        browOp = p.browOp; browRot = p.browAng * .pi / 180; browL = p.browY + p.browLY; browR = p.browY + p.browRY
        mouth = p.mouth; mx = p.mx; mOpen = max(0, p.mOpen); mSmile = p.mSmile; mWide = max(0.2, p.mWide); tongue = p.tongue
        blush = p.blush; glow = max(0, min(1, p.glow)); paw = max(0, min(1, p.paw)); pawX = p.pawX; pawY = p.pawY
        time = p.time; t = p.t; dur = p.dur; fx = p.fx
    }

    /// Feature x after yaw: features slide toward the turned side and the far side compresses.
    public func fxx(_ x: Double) -> Double { x + yaw * 34 + (x * yaw > 0 ? -abs(x) * abs(yaw) * 0.25 : 0) }

    private static func q(_ h: inout Hasher, _ vals: [Double], _ step: Double = 1000) {
        // Doubles, not Int: `time` * 60 overflows a 32-bit Int on arm64_32 watches and traps (BB-1137).
        for v in vals { h.combine(v.isFinite ? (v * step).rounded() : 0) }
    }
    /// Shapes and fx that move with time alone.
    var timeDriven: Bool {
        !fx.isEmpty || ["heart", "star", "spiral"].contains(eyeL) || ["heart", "star", "spiral"].contains(eyeR) || mouth == "wavy"
    }

    /// Everything the Plush frame draws, quantized: an unchanged key means an identical picture (frame policy:
    /// skip the draw).
    public func frameKey(_ p: BearPose) -> Int {
        var h = Hasher()
        BearShot.q(&h, [hx, hy, rot, yaw, scaleX, scaleY, earL, earR, earDrop, openL, openR, eyeSize, gx, gy, sparkle, lid,
                        lidAng, browOp, browRot, browL, browR, mx, mOpen, mSmile, mWide, tongue, blush, glow, paw, pawX, pawY, p.ringOp])
        h.combine(eyeL); h.combine(eyeR); h.combine(mouth); h.combine(p.ringHex); h.combine(fx)
        if timeDriven { BearShot.q(&h, [time], 60) }
        return h.finalize()
    }

    /// The Clay backdrop (ring + contact shadow).
    public func backdropKey(_ p: BearPose) -> Int {
        var h = Hasher()
        BearShot.q(&h, [hx, hy, p.ringOp], 100); h.combine(p.ringHex)
        return h.finalize()
    }

    /// The Clay fx overlay.
    public var overlayKey: Int {
        var h = Hasher()
        h.combine(fx)
        if !fx.isEmpty { BearShot.q(&h, [time], 60); BearShot.q(&h, [hx, hy, rot, scaleX, scaleY, paw, glow, gx, mx, t], 100) }
        return h.finalize()
    }

    /// The v2 eye vocabulary. v1 names map to the nearest v2 shape; the rest keep their v1 drawing.
    public static func shape(_ s: String) -> String {
        switch s {
        case "squint": return "laugh"
        case "wide": return "open"
        default: return s
        }
    }
}

extension BearFaceRig {
    public static let plushGeom = (rx: 112.0, ry: 100.0, cx: 180.0, cy: 192.0)
    static let screenFX: Set<String> = ["sparkles", "hearts", "notes", "zzz", "sweat", "question", "q", "dots", "gear",
                                        "clock", "bulb", "wave", "tears", "orbit"]

    private static func c(_ v: UInt32, _ a: Double = 1) -> Color { BearPalette.hex(v, a) }
    private static func grad(_ stops: [(UInt32, Double, Double)]) -> Gradient {
        Gradient(stops: stops.map { .init(color: c($0.0, $0.1), location: $0.2) })
    }
    /// Canvas2D createRadialGradient(c0, r0, c1, r1) with one centre (see `radial`).
    private static func rg(_ g: GraphicsContext, _ path: Path, _ gr: Gradient, _ c0: CGPoint, _ r0: Double, _ c1: CGPoint, _ r1: Double) {
        radial(g, clip: path, gr, c0, r0, c1, r1)
    }
    private static func circle(_ x: Double, _ y: Double, _ r: Double) -> Path { ellipse(x, y, r, r) }
    private static func h2(_ n: Double) -> Double { let s = sin(n * 127.1) * 43758.5453; return s - floor(s) }

    // MARK: - backdrop (shared by Plush and Clay)

    /// Dark round backdrop and the status ring hugging the bezel (design space 360, already scaled).
    public static func drawBackdrop(_ g: GraphicsContext, _ p: BearPose) {
        let C = BearPalette.self
        radial(g, clip: Path(CGRect(x: 0, y: 0, width: 360, height: 360)), C.bgGradient, P(180, 170), 20, P(180, 180), 190)
        let a = max(0, min(1, p.ringOp))
        let ring = ellipse(180, 180, 172, 172)
        // Glow as a few wide translucent strokes, not a shadow filter (filters force an offscreen pass).
        for (w, o) in [(18.0, 0.08), (11.0, 0.16)] {
            var glow = g
            glow.opacity = min(1, 2 * a) * o
            glow.stroke(ring, with: .color(p.ring), lineWidth: w)
        }
        var r = g
        r.opacity = a
        r.stroke(ring, with: .color(p.ring), lineWidth: 5)
    }

    /// The scene's part behind a Clay bear: orbit tokens at the back, the guardian's shield, the contact shadow.
    public static func drawSceneBack(_ g: GraphicsContext, _ p: BearPose, plan: BearScenePlan) {
        g.drawBear(plan.orbitOps(back: true))
        var stage = g
        stage.concatenate(BearScenePlan.bearTransform)
        let s = BearShot(p)
        drawContactShadow(stage, s)
        var h = stage
        h.translateBy(x: plushGeom.cx + s.hx, y: plushGeom.cy + s.hy)
        h.rotate(by: .radians(s.rot))
        h.scaleBy(x: s.scaleX, y: s.scaleY)
        h.drawBear(plan.backOps())
    }

    /// Soft contact shadow under the head (screen space).
    public static func drawContactShadow(_ g: GraphicsContext, _ s: BearShot) {
        g.fill(ellipse(180 + s.hx * 0.5, 318, 96 * (1 - s.hy * 0.004), 12), with: .color(.black.opacity(0.35)))
    }

    // MARK: - Plush frame

    /// Draws one Plush frame into `g`, with the 360x360 design space scaled to `size` points.
    public static func drawPlush(_ g0: GraphicsContext, _ p: BearPose, size: Double = 360, plan: BearScenePlan? = nil, backdrop: Bool = true) {
        var g = g0
        let k = size / 360
        g.scaleBy(x: k, y: k)
        if backdrop { drawBackdrop(g, p) }
        let s = BearShot(p)
        guard let plan else {
            if backdrop { drawContactShadow(g, s) }
            var h = g
            h.translateBy(x: plushGeom.cx + s.hx, y: plushGeom.cy + s.hy)
            h.rotate(by: .radians(s.rot))
            h.scaleBy(x: s.scaleX, y: s.scaleY)
            plushEar(h, s, -1); plushEar(h, s, 1)
            plushHead(h, s, ring: p.ring)
            plushFeatures(h, s)
            for f in s.fx where !screenFX.contains(f) && localFX.contains(f) { v1Local(f, h, p) }
            plushPaw(h, s)
            drawFX2(g, s, p)
            return
        }
        // Scene: orbit behind, the bear smaller (tinted by its form), props in the rig, orbit in front, flag on top.
        g.drawBear(plan.orbitOps(back: true))
        var stage = g
        stage.concatenate(BearScenePlan.bearTransform)
        var bear = stage
        addTint(&bear, plan.form.tint)
        drawContactShadow(bear, s)
        var h = bear
        h.translateBy(x: plushGeom.cx + s.hx, y: plushGeom.cy + s.hy)
        h.rotate(by: .radians(s.rot))
        h.scaleBy(x: s.scaleX, y: s.scaleY)
        h.drawBear(plan.backOps())
        plushEar(h, s, -1); plushEar(h, s, 1)
        plushHead(h, s, ring: p.ring)
        plushFeatures(h, s)
        h.drawBear(plan.frontOps())
        for f in s.fx where !screenFX.contains(f) && localFX.contains(f) { v1Local(f, h, p) }
        plushPaw(h, s)
        drawFX2(bear, s, p)
        stage.drawBear(plan.restingOps())
        g.drawBear(plan.orbitOps(back: false))
        g.drawBear(plan.flagOps())
    }

    /// The form's tint (the board's CSS filter) as GraphicsContext filters.
    static func addTint(_ g: inout GraphicsContext, _ t: BearForm.Tint) {
        if t.isIdentity { return }
        if t.grayscale != 0 { g.addFilter(.grayscale(t.grayscale)) }
        if t.saturate != 1 { g.addFilter(.saturation(t.saturate)) }
        if t.hue != 0 { g.addFilter(.hueRotation(.degrees(t.hue))) }
        if t.contrast != 1 { g.addFilter(.contrast(t.contrast)) }
        if t.brightness < 1 { g.addFilter(.colorMultiply(Color(white: t.brightness))) }
        else if t.brightness > 1 { g.addFilter(.brightness(t.brightness - 1)) }
    }

    static func plushEar(_ h: GraphicsContext, _ s: BearShot, _ side: Double) {
        var e = h
        e.translateBy(x: side * 78, y: -72 + s.earDrop * 14)
        e.rotate(by: .radians((side < 0 ? s.earL : s.earR) + side * 0.15 + side * s.earDrop * 0.5))
        rg(e, circle(0, -6, 38), grad([(0xc9935f, 1, 0), (0x8f5d37, 1, 1)]), P(-side * 8, -12), 4, P(0, 0), 42)
        rg(e, circle(0, -4, 21), grad([(0xffc9bb, 1, 0), (0xe59a8a, 1, 1)]), P(0, -2), 2, P(0, -4), 24)
    }

    static func plushHead(_ h: GraphicsContext, _ s: BearShot, ring: Color) {
        let rx = plushGeom.rx, ry = plushGeom.ry
        var edge = Path()
        for i in 0...120 {
            let a = Double(i) / 120 * 2 * .pi, k = 1 + 0.012 * sin(a * 34) + 0.006 * sin(a * 13 + 1)
            let q = P(cos(a) * rx * k, sin(a) * ry * k)
            if i == 0 { edge.move(to: q) } else { edge.addLine(to: q) }
        }
        edge.closeSubpath()
        rg(h, edge, grad([(0xe3ad76, 1, 0), (0xc08550, 1, 0.45), (0x7f4f2c, 1, 1)]), P(-38 + s.yaw * 20, -52), 10, P(0, 0), rx * 1.15)
        // fur strokes
        var fur = Path()
        for i in 0..<70 {
            let fi = Double(i), a = h2(fi) * 2 * .pi, r = 0.35 + 0.55 * h2(fi + 9)
            let x = cos(a) * rx * r, y = sin(a) * ry * r
            fur.move(to: P(x, y)); fur.addLine(to: P(x + 2 * cos(a + 0.4), y + 5))
        }
        h.stroke(fur, with: .color(c(0xffdcb4, 0.10)), style: StrokeStyle(lineWidth: 1.2, lineCap: .round))
        // rim light (lower/left edge), bounce light in the ring colour, warm key glow from the top left
        var lit = h
        let head = ellipse(0, 0, rx, ry)
        lit.clip(to: head)
        let box = Path(CGRect(x: -rx, y: -ry, width: rx * 2, height: ry * 2))
        lit.fill(box, with: .radialGradient(grad([(0xffe6c8, 0, 0), (0xffe6c8, 0, 0.72), (0xffe6c8, 0.28, 1)]),
                                            center: P(48, -42), startRadius: 0, endRadius: 150))
        lit.fill(box, with: .linearGradient(Gradient(colors: [ring.opacity(0), ring.opacity(0.14)]),
                                            startPoint: P(0, ry * 0.4), endPoint: P(0, ry)))
        if s.glow > 0 {
            lit.fill(box, with: .radialGradient(Gradient(colors: [c(0xffe28c, 0.55 * s.glow), c(0xffe28c, 0)]),
                                                center: P(-100, -100), startRadius: 10, endRadius: 260))
        }
        // muzzle + nose
        let mx = s.fxx(0) * 0.8
        rg(h, ellipse(mx, 42, 54, 39 + s.mOpen * 8), grad([(0xfff0d8, 1, 0), (0xe8c79c, 1, 1)]), P(mx - 10, 24), 4, P(mx, 40), 58)
        var nose = Path()
        nose.move(to: P(mx - 13, 22))
        nose.addQuadCurve(to: P(mx + 13, 22), control: P(mx, 14))
        nose.addQuadCurve(to: P(mx, 37), control: P(mx + 12, 34))
        nose.addQuadCurve(to: P(mx - 13, 22), control: P(mx - 12, 34))
        h.fill(nose, with: .color(BearPalette.nose))
        ell(h, mx - 4, 21, 4.5, 2.5, c(0xffffff, 0.55), -0.3)
    }

    // MARK: - features

    static func plushFeatures(_ h: GraphicsContext, _ s: BearShot) {
        if s.blush > 0 {
            for side in [-1.0, 1.0] {
                let x = s.fxx(side * 70), y = 28.0
                h.fill(ellipse(x, y, 24, 16), with: .radialGradient(
                    Gradient(colors: [c(0xff6ea0, min(1, 0.65 * s.blush)), c(0xff6ea0, 0)]),
                    center: P(x, y), startRadius: 1, endRadius: 22))
            }
        }
        plushEye(h, s, -1); plushEye(h, s, 1)
        plushBrows(h, s)
        plushMouth(h, s)
    }

    static let plushInk: UInt32 = 0x24150e

    static func plushEye(_ h0: GraphicsContext, _ s: BearShot, _ side: Double) {
        var h = h0
        let raw = side < 0 ? s.eyeL : s.eyeR
        let shape = BearShot.shape(raw)
        let x = s.fxx(side * 42), y = -6.0, r = 15 * s.eyeSize * (raw == "wide" ? 1.12 : 1)
        let open = side < 0 ? s.openL : s.openR
        let ink = c(plushInk)
        func line(_ w: Double, _ build: (inout Path) -> Void) { stroke(h, w, ink, build) }
        switch shape {
        case "happy":
            line(6.5) { $0.move(to: P(x - r, y + 4)); $0.addQuadCurve(to: P(x + r, y + 4), control: P(x, y - r * 1.15)) }
        case "closed":
            line(5) { $0.move(to: P(x - r, y)); $0.addQuadCurve(to: P(x + r, y), control: P(x, y + r * 0.8)) }
        case "laugh":
            let d: Double = side < 0 ? 1 : -1
            line(6) { $0.move(to: P(x - r * 0.8 * d, y - r * 0.7)); $0.addLine(to: P(x + r * 0.7 * d, y)); $0.addLine(to: P(x - r * 0.8 * d, y + r * 0.7)) }
        case "x":
            line(6) {
                $0.move(to: P(x - r * 0.7, y - r * 0.7)); $0.addLine(to: P(x + r * 0.7, y + r * 0.7))
                $0.move(to: P(x + r * 0.7, y - r * 0.7)); $0.addLine(to: P(x - r * 0.7, y + r * 0.7))
            }
        case "heart":
            let pulse = 1 + 0.08 * sin(s.time * 2 * .pi * 1.6)
            h.fill(heart2(x, y, r * 1.05 * pulse), with: .color(c(0xff3f7f)))
            ell(h, x - r * 0.45, y - r * 0.45, r * 0.22, r * 0.15, c(0xffffff, 0.7), -0.6)
        case "open":
            if open < 0.12 {
                line(6.5) { $0.move(to: P(x - r, y)); $0.addQuadCurve(to: P(x + r, y), control: P(x, y + 5)) }
                return
            }
            if s.lid > 0.01 {
                // upper lid: a half-plane cut, slanted toward the nose (angry) or outward (sad)
                let a = side * -s.lidAng * .pi / 180
                let cut = Path(CGRect(x: -60, y: -r * 1.2 + 2.4 * r * s.lid, width: 120, height: 80))
                h.clip(to: cut.applying(CGAffineTransform(rotationAngle: a).concatenating(CGAffineTransform(translationX: x, y: y))))
            }
            let ry = r * 1.12 * max(0, min(1, open)), gx = s.gx * 5, gy = s.gy * 5
            var ball = h
            ball.clip(to: ellipse(x, y, r, ry))
            ball.fill(Path(CGRect(x: x - r, y: y - r * 1.2, width: r * 2, height: r * 2.4)), with: .radialGradient(
                grad([(0x6b3b22, 1, 0), (0x2a160d, 1, 0.45), (0x120806, 1, 1)]),
                center: P(x + gx, y + gy + ry * 0.2), startRadius: 1, endRadius: r * 1.25))
            ell(ball, x + gx, y + gy + ry * 0.45, r * 0.6, ry * 0.35, c(0xffbe8c, 0.22))
            if open > 0.35 && s.sparkle > 0 {
                let k = min(1.3, s.sparkle * 0.8)
                ell(h, x - r * 0.35 + gx, y - ry * 0.4 + gy, r * 0.32 * k, r * 0.28 * k, .white, -0.5)
                ell(h, x + r * 0.38 + gx, y + ry * 0.32 + gy, r * 0.13, r * 0.13, .white)
                if s.sparkle > 1.4 { ell(h, x + r * 0.1 + gx, y - ry * 0.65 + gy, r * 0.08, r * 0.08, .white) }
            }
        default:
            // v1-only shapes (sad, star, spiral, wink): the v1 drawing, scaled into the v2 head.
            var v = h0
            v.scaleBy(x: 0.875, y: 0.875)
            var p = BearPose()
            p.eyeL = raw; p.eyeR = raw; p.openL = open; p.openR = open; p.eyeSize = s.eyeSize
            p.gx = s.gx * 6; p.gy = s.gy * 6; p.sparkle = s.sparkle; p.time = s.time
            v.translateBy(x: s.fxx(side * 42) / 0.875 - side * 48, y: 0)
            drawEye(v, p, left: side < 0)
        }
    }

    static func plushBrows(_ h: GraphicsContext, _ s: BearShot) {
        if s.browOp <= 0.01 { return }
        for side in [-1.0, 1.0] {
            var b = h
            b.opacity = min(1, s.browOp)
            b.translateBy(x: s.fxx(side * 42), y: -34 * s.eyeSize + (side < 0 ? s.browL : s.browR))
            b.rotate(by: .radians(side * s.browRot))
            stroke(b, 5.5, c(0x5e3a22)) { $0.move(to: P(-11, 2)); $0.addQuadCurve(to: P(11, 1), control: P(0, -4)) }
        }
    }

    static func plushMouth(_ h: GraphicsContext, _ s: BearShot) {
        let x = s.fxx(0) * 0.8 + s.mx * 0.9, y = 48.0, w = 17 * s.mWide, o = s.mOpen, sm = s.mSmile
        let ink = c(0x3a2014)
        if s.mouth == "w" {
            let k = 6 + 3 * sm
            stroke(h, 4, ink) {
                $0.move(to: P(x - 14, y - 2)); $0.addQuadCurve(to: P(x, y - 1), control: P(x - 7, y + k))
                $0.addQuadCurve(to: P(x + 14, y - 2), control: P(x + 7, y + k))
            }
            return
        }
        if s.mouth == "wavy" {
            stroke(h, 4, ink) { path in
                for i in 0...24 {
                    let u = Double(i) / 24, xx = x - w + u * w * 2, yy = y + 2 + sin(u * .pi * 4 + s.time * 10) * 3
                    if i == 0 { path.move(to: P(xx, yy)) } else { path.addLine(to: P(xx, yy)) }
                }
            }
            return
        }
        if o < 0.06 {
            stroke(h, 4, ink) {
                if sm > 0.2 && s.mWide > 0.8 {
                    $0.move(to: P(x - w, y - 3 - sm * 2)); $0.addQuadCurve(to: P(x, y), control: P(x - w / 2, y + 6 * sm))
                    $0.addQuadCurve(to: P(x + w, y - 3 - sm * 2), control: P(x + w / 2, y + 6 * sm))
                } else {
                    $0.move(to: P(x - w * 0.8, y + 3 - 3 * sm)); $0.addQuadCurve(to: P(x + w * 0.8, y + 3 - 3 * sm), control: P(x, y + 3 + 6 * sm))
                }
            }
            return
        }
        let hh = 6 + 26 * min(1.2, o)
        var m = Path()
        m.move(to: P(x - w, y - 2 - 2 * sm))
        m.addQuadCurve(to: P(x + w, y - 2 - 2 * sm), control: P(x, y + 2))
        m.addQuadCurve(to: P(x, y + hh), control: P(x + w * 0.9, y + hh))
        m.addQuadCurve(to: P(x - w, y - 2 - 2 * sm), control: P(x - w * 0.9, y + hh))
        m.closeSubpath()
        h.fill(m, with: .color(c(0x7a2e2a)))
        if o > 0.2 || s.tongue > 0.01 {
            var t = h
            t.clip(to: m)
            ell(t, x, y + hh + 2, w * 0.7, hh * 0.45, c(0xff8a9a))
        }
    }

    static func plushPaw(_ h: GraphicsContext, _ s: BearShot) {
        if s.paw <= 0.01 { return }
        var g = h
        g.translateBy(x: s.fxx(s.pawX), y: 112 - 30 * s.paw + s.pawY)
        rg(g, ellipse(0, 0, 30, 24), grad([(0xcf9a66, 1, 0), (0xa06a3f, 1, 1)]), P(-6, -8), 2, P(0, 0), 32)
        let pad = c(0xf2c3a8)
        ell(g, 0, 5, 11, 8, pad)
        for d in [-12.0, 0, 12] { ell(g, d, -10, 4.5, 4.5, pad) }
    }

    /// draw2d.js heartPath (wider lobes than the v1 heart).
    static func heart2(_ x: Double, _ y: Double, _ s: Double) -> Path {
        var p = Path()
        p.move(to: P(x, y + s * 0.9))
        p.addCurve(to: P(x, y - s * 0.45), control1: P(x - s * 1.6, y - s * 0.1), control2: P(x - s * 0.9, y - s * 1.3))
        p.addCurve(to: P(x, y + s * 0.9), control1: P(x + s * 0.9, y - s * 1.3), control2: P(x + s * 1.6, y - s * 0.1))
        p.closeSubpath()
        return p
    }

    /// v1 head-local fx (tear, streams, blushlines, tongueout, antenna, book, bubble) scaled into the v2 head.
    static func v1Local(_ name: String, _ h: GraphicsContext, _ p: BearPose) {
        var v = h
        v.scaleBy(x: 0.9, y: 0.9)
        drawFX(name, v, p)
    }

    /// The 2D layer drawn over a Clay bear (design space, already scaled): v1 head-local fx in the head transform,
    /// then the v2 fx particles.
    public static func drawOverlay(_ g: GraphicsContext, _ p: BearPose, plan: BearScenePlan? = nil) {
        let s = BearShot(p)
        if let plan {
            var stage = g
            stage.concatenate(BearScenePlan.bearTransform)
            var h = stage
            h.translateBy(x: plushGeom.cx + s.hx, y: plushGeom.cy + s.hy)
            h.rotate(by: .radians(s.rot))
            h.scaleBy(x: s.scaleX, y: s.scaleY)
            h.drawBear(plan.frontOps())
            for f in s.fx where !screenFX.contains(f) && localFX.contains(f) { v1Local(f, h, p) }
            drawFX2(stage, s, p)
            stage.drawBear(plan.restingOps())
            g.drawBear(plan.orbitOps(back: false))
            g.drawBear(plan.flagOps())
            return
        }
        if s.fx.contains(where: { !screenFX.contains($0) && localFX.contains($0) }) {
            var h = g
            h.translateBy(x: plushGeom.cx + s.hx, y: plushGeom.cy + s.hy)
            h.rotate(by: .radians(s.rot))
            h.scaleBy(x: s.scaleX, y: s.scaleY)
            for f in s.fx where !screenFX.contains(f) && localFX.contains(f) { v1Local(f, h, p) }
        }
        drawFX2(g, s, p)
    }

    // MARK: - v2 fx (screen space, after the head)

    /// The fx particles (2D, on top of either renderer). `p` supplies the v1 fx the board has no v2 drawing for.
    public static func drawFX2(_ g: GraphicsContext, _ s: BearShot, _ p: BearPose) {
        let t = s.time
        for name in s.fx {
            var c0 = g
            switch name {
            case "sparkles":
                for i in 0..<4 {
                    let fi = Double(i), ph = (t * 0.7 + fi / 4).truncatingRemainder(dividingBy: 1), a = sin(ph * .pi)
                    c0.opacity = a
                    c0.fill(starPath(60 + fi * 80 + 10 * sin(fi * 3), 70 + 40 * sin(fi * 2.1) - 20 * ph, 7 * a, 0.38, 4, 0),
                            with: .color(c(0xffd166)))
                }
            case "hearts":
                for i in 0..<3 {
                    let ph = (t * 0.45 + Double(i) / 3).truncatingRemainder(dividingBy: 1)
                    var hh = g; hh.opacity = sin(ph * .pi)
                    hh.fill(heart2([52.0, 308, 272][i], 290 - ph * 220, Double(9 + 4 * (i % 2))), with: .color(c(0xff4f8b)))
                }
            case "notes":
                for i in 0..<3 {
                    let ph = (t * 0.5 + Double(i) / 3).truncatingRemainder(dividingBy: 1)
                    var n = g; n.opacity = sin(ph * .pi)
                    note(n, (i % 2 == 1 ? 270 : 60) + 20 * sin(t * 2 + Double(i)), 260 - ph * 200, double: i % 2 == 1)
                }
            case "zzz":
                for i in 0..<3 {
                    let ph = (t * 0.35 + Double(i) / 3).truncatingRemainder(dividingBy: 1), z = (16 + ph * 18) * 0.32
                    var n = g; n.opacity = sin(ph * .pi)
                    let x = 262 + ph * 50, y = 112 - ph * 80
                    stroke(n, 3.5, c(0xb9c4ff)) {
                        $0.move(to: P(x - z, y - z)); $0.addLine(to: P(x + z, y - z)); $0.addLine(to: P(x - z, y + z)); $0.addLine(to: P(x + z, y + z))
                    }
                }
            case "sweat":
                let y = 88 + (t * 30).truncatingRemainder(dividingBy: 30)
                var d = Path()
                d.move(to: P(292, y - 14)); d.addQuadCurve(to: P(292, y + 6), control: P(302, y))
                d.addQuadCurve(to: P(292, y - 14), control: P(282, y))
                c0.fill(d, with: .color(c(0x8fd3ff)))
            case "question", "q":
                c0.opacity = sin(min(t * 6, .pi / 2))
                c0.translateBy(x: 298, y: 86)
                c0.rotate(by: .radians(0.2 * sin(t * 3)))
                stroke(c0, 7, c(0x8fd0ff)) { arc(&$0, 0, -10, 11, .pi * 1.05, .pi * 2.35); $0.addQuadCurve(to: P(0, 10), control: P(0, 2)) }
                ell(c0, 0, 22, 4.5, 4.5, c(0x8fd0ff))
            case "dots":
                for i in 0..<3 {
                    let fi = Double(i)
                    var d = g; d.opacity = 0.35 + 0.65 * max(0, sin(t * 5 - fi * 0.9))
                    ell(d, 262 + fi * 20, 70 - fi * 14, 5 + fi * 2, 5 + fi * 2, c(0xd9c8ff))
                }
            case "gear":
                c0.translateBy(x: 292, y: 76)
                c0.rotate(by: .radians(t * 1.8))
                var teeth = Path()
                for i in 0..<8 {
                    let a = Double(i + 1) * 2 * .pi / 8
                    teeth.addPath(Path(CGRect(x: -4, y: -22, width: 8, height: 10)).applying(CGAffineTransform(rotationAngle: a)))
                }
                teeth.addPath(circle(0, 0, 15))
                c0.fill(teeth, with: .color(c(0xcbb8ff)))
                ell(c0, 0, 0, 6, 6, c(0x24152e))
            case "clock":
                c0.opacity = max(0, min(1, s.paw))
                c0.translateBy(x: 262, y: 282)
                c0.fill(circle(0, 0, 24), with: .color(c(0xfff3e0)))
                c0.stroke(circle(0, 0, 24), with: .color(c(0x8f5d37)), lineWidth: 4)
                stroke(c0, 3.5, c(0x3a2014)) {
                    $0.move(to: P(0, 0)); $0.addLine(to: P(9 * cos(t * 2 - 1.6), 9 * sin(t * 2 - 1.6)))
                    $0.move(to: P(0, 0)); $0.addLine(to: P(15 * cos(t * 9), 15 * sin(t * 9)))
                }
            case "bulb":
                let a = max(0, min(1, s.glow * 1.5))
                if a <= 0 { break }
                c0.opacity = a
                c0.translateBy(x: 70, y: 70)
                c0.fill(circle(0, 0, 60), with: .radialGradient(Gradient(colors: [c(0xffe178, 0.55), c(0xffe178, 0)]),
                                                               center: P(0, 0), startRadius: 2, endRadius: 60))
                c0.fill(circle(0, 0, 18), with: .color(c(0xffe27a)))
                c0.fill(Path(CGRect(x: -8, y: 16, width: 16, height: 10)), with: .color(c(0xc9b99a)))
            case "wave":
                for i in 0..<3 {
                    let fi = Double(i)
                    var w = g; w.opacity = 0.75 * (1 - fi / 3)
                    stroke(w, 4, c(0x8fd0ff)) { arc(&$0, 300, 150, 14 + fi * 12, -0.6, 0.6) }
                }
            case "tears":
                let ph = (t * 1.4).truncatingRemainder(dividingBy: 1)
                c0.opacity = 1 - ph
                for side in [-1.0, 1.0] {
                    ell(c0, 180 + side * (68 + ph * 40), 180 - ph * 30 + ph * ph * 80, 5, 5, c(0x8fd3ff))
                }
            case "orbit":
                for i in 0..<3 {
                    let a = t * 2.4 + Double(i) * 2 * .pi / 3
                    c0.fill(starPath(180 + 70 * cos(a), 80 + 16 * sin(a), 8, 0.38, 4, 0), with: .color(c(0xffd166)))
                }
            default:
                if !localFX.contains(name) {
                    // v1 head-relative fx (exclaim, vein, halo): v1 placement around the head centre.
                    var around = g
                    around.translateBy(x: headCX, y: headCY)
                    around.scaleBy(x: 0.92, y: 0.92)
                    around.translateBy(x: -headCX, y: -headCY)
                    drawFX(name, around, p)
                }
            }
        }
    }

    /// A ♪ (or ♫ when `double`) as paths, so no font is needed.
    static func note(_ g: GraphicsContext, _ x: Double, _ y: Double, double: Bool) {
        let col = c(0xff9be6)
        ell(g, x, y, 7, 5.5, col, -0.4)
        if double {
            ell(g, x + 18, y - 4, 7, 5.5, col, -0.4)
            stroke(g, 3, col) { $0.move(to: P(x + 6, y - 2)); $0.addLine(to: P(x + 6, y - 24)); $0.addLine(to: P(x + 24, y - 28)); $0.addLine(to: P(x + 24, y - 6)) }
        } else {
            stroke(g, 3, col) { $0.move(to: P(x + 6, y - 2)); $0.addLine(to: P(x + 6, y - 26)); $0.addLine(to: P(x + 16, y - 20)) }
        }
    }
}
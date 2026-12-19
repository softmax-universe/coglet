import CoreGraphics
import Foundation
import SwiftUI

// Bear face v2 "Plush": the 2D rig rebuilt with volume (soft key light, rim and bounce light, scalloped fuzzy edge),
// squash/stretch, ears that drop and spring, glossy eyes and the v2 fx. Port of plush.js + draw2d.js in
// docs/plans/assets/2026-10-17-bear-face-v2/. Native SwiftUI drawing only (no withCGContext: it drew black on a
// real Apple Watch), so the same code runs on iPhone, Mac and Watch.
//
// BearPose keeps the v1 units (degrees, gaze in px). `BearShot` converts once per frame to the board's units.

extension BearFaceRig {
    public static let plushGeom = (rx: 112.0, ry: 100.0, cx: 180.0, cy: 192.0)
    static let screenFX: Set<String> = ["sparkles", "hearts", "notes", "zzz", "sweat", "question", "q", "dots", "gear",
                                        "clock", "bulb", "wave", "tears", "orbit"]

    static func c(_ v: UInt32, _ a: Double = 1) -> Color { BearPalette.hex(v, a) }
    static func grad(_ stops: [(UInt32, Double, Double)]) -> Gradient {
        Gradient(stops: stops.map { .init(color: c($0.0, $0.1), location: $0.2) })
    }
    /// Canvas2D createRadialGradient(c0, r0, c1, r1) with one centre (see `radial`).
    static func rg(_ g: GraphicsContext, _ path: Path, _ gr: Gradient, _ c0: CGPoint, _ r0: Double, _ c1: CGPoint, _ r1: Double) {
        radial(g, clip: path, gr, c0, r0, c1, r1)
    }
    static func circle(_ x: Double, _ y: Double, _ r: Double) -> Path { ellipse(x, y, r, r) }
    static func h2(_ n: Double) -> Double { let s = sin(n * 127.1) * 43758.5453; return s - floor(s) }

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

    /// Fixed vector monograms: no platform font lookup or rasterizer enters the frame.
    private static let badgeGlyphs: [String: [[CGPoint]]] = [
        "A": [[P(0, 16), P(6, 0), P(12, 16)], [P(3, 9), P(9, 9)]],
        "B": [[P(0, 16), P(0, 0), P(8, 0), P(12, 4), P(8, 8), P(0, 8)], [P(8, 8), P(12, 12), P(8, 16), P(0, 16)]],
        "C": [[P(12, 1), P(3, 0), P(0, 4), P(0, 12), P(3, 16), P(12, 15)]],
        "D": [[P(0, 16), P(0, 0), P(7, 0), P(12, 5), P(12, 11), P(7, 16), P(0, 16)]],
        "E": [[P(12, 0), P(0, 0), P(0, 16), P(12, 16)], [P(0, 8), P(9, 8)]],
        "F": [[P(12, 0), P(0, 0), P(0, 16)], [P(0, 8), P(9, 8)]],
        "G": [[P(12, 2), P(3, 0), P(0, 4), P(0, 12), P(3, 16), P(12, 16), P(12, 8), P(7, 8)]],
        "H": [[P(0, 0), P(0, 16)], [P(12, 0), P(12, 16)], [P(0, 8), P(12, 8)]],
        "I": [[P(2, 0), P(10, 0)], [P(6, 0), P(6, 16)], [P(2, 16), P(10, 16)]],
        "J": [[P(0, 0), P(12, 0), P(12, 12), P(9, 16), P(3, 16), P(0, 12)]],
        "K": [[P(0, 0), P(0, 16)], [P(12, 0), P(0, 8), P(12, 16)]],
        "L": [[P(0, 0), P(0, 16), P(12, 16)]],
        "M": [[P(0, 16), P(0, 0), P(6, 8), P(12, 0), P(12, 16)]],
        "N": [[P(0, 16), P(0, 0), P(12, 16), P(12, 0)]],
        "O": [[P(3, 0), P(9, 0), P(12, 4), P(12, 12), P(9, 16), P(3, 16), P(0, 12), P(0, 4), P(3, 0)]],
        "P": [[P(0, 16), P(0, 0), P(9, 0), P(12, 4), P(9, 8), P(0, 8)]],
        "Q": [[P(3, 0), P(9, 0), P(12, 4), P(12, 12), P(9, 16), P(3, 16), P(0, 12), P(0, 4), P(3, 0)], [P(7, 11), P(13, 17)]],
        "R": [[P(0, 16), P(0, 0), P(9, 0), P(12, 4), P(9, 8), P(0, 8)], [P(7, 8), P(12, 16)]],
        "S": [[P(12, 1), P(3, 0), P(0, 4), P(3, 8), P(9, 8), P(12, 12), P(9, 16), P(0, 15)]],
        "T": [[P(0, 0), P(12, 0)], [P(6, 0), P(6, 16)]],
        "U": [[P(0, 0), P(0, 12), P(3, 16), P(9, 16), P(12, 12), P(12, 0)]],
        "V": [[P(0, 0), P(6, 16), P(12, 0)]],
        "W": [[P(0, 0), P(2, 16), P(6, 8), P(10, 16), P(12, 0)]],
        "X": [[P(0, 0), P(12, 16)], [P(12, 0), P(0, 16)]],
        "Y": [[P(0, 0), P(6, 8), P(12, 0)], [P(6, 8), P(6, 16)]],
        "Z": [[P(0, 0), P(12, 0), P(0, 16), P(12, 16)]],
    ]

    /// `h` is already translated, rotated and scaled into the head's design space.
    static func drawForeheadBadge(_ h: GraphicsContext, _ s: BearShot, _ badge: BearForeheadBadge) {
        var g = h
        g.translateBy(x: s.fxx(0), y: -62)
        let disc = circle(0, 0, 18)
        g.fill(disc, with: .color(c(0x181224, 0.88)))
        g.stroke(disc, with: .color(c(0xf4f2f8)), lineWidth: 2.5)
        guard let strokes = badgeGlyphs[badge.symbol] else { return }
        var glyph = Path()
        for points in strokes {
            guard let first = points.first else { continue }
            glyph.move(to: CGPoint(x: first.x - 6, y: first.y - 8))
            for point in points.dropFirst() { glyph.addLine(to: CGPoint(x: point.x - 6, y: point.y - 8)) }
        }
        g.stroke(glyph, with: .color(c(0xf4f2f8)),
                 style: StrokeStyle(lineWidth: 3.2, lineCap: .round, lineJoin: .round))
    }

    /// Conservative head-space projection of the Metal paw ellipsoid (32 x 26 design units).
    /// Clip only the badge, not the pre-existing FX or props. Nil badges never enter this path.
    private static func drawClayForeheadBadge(_ h: GraphicsContext, _ s: BearShot,
                                              _ badge: BearForeheadBadge, tint: BearForm.Tint? = nil) {
        var stage = h
        if let tint { addTint(&stage, tint, clay: true) }
        if s.paw > 0.01 {
            // Invert BearClay.metal's toLocal yaw (orthographic camera, z = -0.75).
            let sx = max(s.scaleX, 0.2)
            let x = cos(s.yaw) * s.pawX - 75 * sin(s.yaw) / sx
            let rx = hypot(32 * cos(s.yaw), 26 * sin(s.yaw) / sx)
            let paw = ellipse(x, 112 - 30 * s.paw + s.pawY, rx, 26)
            stage.clip(to: paw, options: .inverse)
        }
        drawForeheadBadge(stage, s, badge)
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
            if let badge = s.badge { drawForeheadBadge(h, s, badge) }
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
        if let badge = s.badge { drawForeheadBadge(h, s, badge) }
        h.drawBear(plan.frontOps())
        for f in s.fx where !screenFX.contains(f) && localFX.contains(f) { v1Local(f, h, p) }
        plushPaw(h, s)
        drawFX2(bear, s, p)
        stage.drawBear(plan.restingOps())
        g.drawBear(plan.orbitOps(back: false))
        g.drawBear(plan.flagOps())
    }

    /// The form's tint (the board's CSS filter) as GraphicsContext filters.
    static func addTint(_ g: inout GraphicsContext, _ t: BearForm.Tint, clay: Bool = false) {
        if t.isIdentity { return }
        if t.grayscale != 0 { g.addFilter(.grayscale(t.grayscale)) }
        if t.saturate != 1 { g.addFilter(.saturation(t.saturate)) }
        if t.hue != 0 { g.addFilter(.hueRotation(.degrees(t.hue))) }
        if t.contrast != 1 { g.addFilter(.contrast(t.contrast)) }
        if clay { g.addFilter(.brightness(t.brightness - 1)) }
        else if t.brightness < 1 { g.addFilter(.colorMultiply(Color(white: t.brightness))) }
        else if t.brightness > 1 { g.addFilter(.brightness(t.brightness - 1)) }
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
            if let badge = s.badge { drawClayForeheadBadge(h, s, badge, tint: plan.form.tint) }
            h.drawBear(plan.frontOps())
            for f in s.fx where !screenFX.contains(f) && localFX.contains(f) { v1Local(f, h, p) }
            drawFX2(stage, s, p)
            stage.drawBear(plan.restingOps())
            g.drawBear(plan.orbitOps(back: false))
            g.drawBear(plan.flagOps())
            return
        }
        if s.badge != nil || s.fx.contains(where: { !screenFX.contains($0) && localFX.contains($0) }) {
            var h = g
            h.translateBy(x: plushGeom.cx + s.hx, y: plushGeom.cy + s.hy)
            h.rotate(by: .radians(s.rot))
            h.scaleBy(x: s.scaleX, y: s.scaleY)
            if let badge = s.badge { drawClayForeheadBadge(h, s, badge) }
            for f in s.fx where !screenFX.contains(f) && localFX.contains(f) { v1Local(f, h, p) }
        }
        drawFX2(g, s, p)
    }
}

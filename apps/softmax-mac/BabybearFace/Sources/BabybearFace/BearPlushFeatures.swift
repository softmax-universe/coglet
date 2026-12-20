import CoreGraphics
import Foundation
import SwiftUI

// Plush face features: blush, eyes, brows, mouth and the raised paw.

extension BearFaceRig {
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

}

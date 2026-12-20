import CoreGraphics
import Foundation
import SwiftUI

// Plush head and ears: the scalloped fuzzy head with key/rim/bounce light, muzzle and nose.

extension BearFaceRig {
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

}

import CoreGraphics
import Foundation
import SwiftUI

// Plush fx: v1 head-local fx scaled into the v2 head and the v2 fx particles.

extension BearFaceRig {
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

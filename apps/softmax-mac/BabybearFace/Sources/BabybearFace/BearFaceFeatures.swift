import CoreGraphics
import Foundation
import SwiftUI

extension BearFaceRig {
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
        case "headwrap":
            // Injured (no working router): cream gauze wrapped across the forehead above the dazed eyes,
            // with a first-aid cross plaster. Head-locked and clipped to the head silhouette.
            var w = g
            w.clip(to: ellipse(0, 0, 127, 113))
            let gauze = Color(red: 0xF5 / 255.0, green: 0xED / 255.0, blue: 0xE0 / 255.0)
            let gauzeHi = Color(red: 0xFF / 255.0, green: 0xFD / 255.0, blue: 0xF8 / 255.0)
            let fold = Color(red: 0xD8 / 255.0, green: 0xCB / 255.0, blue: 0xB8 / 255.0)
            var band = Path()
            band.move(to: P(-140, -62)); band.addQuadCurve(to: P(140, -62), control: P(0, -92))
            band.addLine(to: P(140, -34)); band.addQuadCurve(to: P(-140, -34), control: P(0, -62))
            band.closeSubpath()
            w.fill(band, with: .color(gauze))
            var hi = Path()
            hi.move(to: P(-140, -84)); hi.addQuadCurve(to: P(140, -84), control: P(0, -112))
            hi.addLine(to: P(140, -60)); hi.addQuadCurve(to: P(-140, -60), control: P(0, -88))
            hi.closeSubpath()
            w.fill(hi, with: .color(gauzeHi))
            for i in 0..<7 {
                let x = -105 + Double(i) * 35
                stroke(w, 2, fold) { $0.move(to: P(x - 9, -80 + abs(x) * 0.04)); $0.addLine(to: P(x + 9, -36 + abs(x) * 0.02)) }
            }
            stroke(w, 2, fold) { $0.move(to: P(-140, -62)); $0.addQuadCurve(to: P(140, -62), control: P(0, -92)) }
            stroke(w, 2, fold) { $0.move(to: P(-140, -34)); $0.addQuadCurve(to: P(140, -34), control: P(0, -62)) }
            // First-aid plaster with a red cross, slightly rotated.
            var pl = w
            pl.translateBy(x: 38, y: -60); pl.rotate(by: .radians(0.2))
            let patch = Path(roundedRect: CGRect(x: -17, y: -13, width: 34, height: 26), cornerRadius: 6)
            pl.fill(patch, with: .color(Color(red: 1, green: 0xF5 / 255.0, blue: 0xEC / 255.0)))
            pl.stroke(patch, with: .color(fold), lineWidth: 1.5)
            let red = Color(red: 0xE8 / 255.0, green: 0x48 / 255.0, blue: 0x55 / 255.0)
            pl.fill(Path(CGRect(x: -3, y: -9, width: 6, height: 18)), with: .color(red))
            pl.fill(Path(CGRect(x: -9, y: -3, width: 18, height: 6)), with: .color(red))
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
}

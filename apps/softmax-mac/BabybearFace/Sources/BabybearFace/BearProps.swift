import CoreGraphics
import Foundation
import SwiftUI

// The prop kit: one vector sprite per activity (18), the worn costumes and the transformations (forms). A
// line-for-line port of docs/plans/assets/2026-10-22-bear-body-language/{props,forms}.js onto BearCtx, drawn in head
// space with the grip at the origin, pointing up. Native paths only (Watch-safe).

/// The 18 props. `result` shows `gem`; an unclassified activity (`other`) shows a gem token and has no paw prop.
public enum BearPropKind: String, CaseIterable, Sendable {
    case pickaxe, magnifier, phone, notebook, wrench, laptop, headphones, hourglass, envelope, basket, dumbbell
    case map, umbrella, clipboard, book, broom, telescope, gem
}

/// Costumes (worn) and form dressings, drawn in head space (origin = head centre).
public enum BearCostume: String, CaseIterable, Sendable {
    case headphones, headset, earmuffs, nightcap, visor, helmet, shades, bowtie, shield, cracks
}

public enum BearPropKit {
    static let TAU = Double.pi * 2
    static let INK = "#3a2014", WOOD = "#9a6a3e", STEEL = "#cfd6e2", STEEL2 = "#8e98aa"

    static func clamp(_ v: Double, _ a: Double, _ b: Double) -> Double { max(a, min(b, v)) }
    static func lerp(_ a: Double, _ b: Double, _ t: Double) -> Double { a + (b - a) * t }

    static func rr(_ c: BearCtx, _ x: Double, _ y: Double, _ w: Double, _ h: Double, _ r: Double) {
        c.beginPath(); c.roundRect(x, y, w, h, r)
    }
    static func line(_ c: BearCtx, _ w: Double, _ col: BearPaint, _ pts: [(Double, Double)]) {
        c.strokeStyle = col; c.lineWidth = w; c.lineCap = .round; c.lineJoin = .round
        c.beginPath()
        for (i, p) in pts.enumerated() { if i == 0 { c.moveTo(p.0, p.1) } else { c.lineTo(p.0, p.1) } }
        c.stroke()
    }
    private static func disc(_ c: BearCtx, _ x: Double, _ y: Double, _ r: Double) {
        c.beginPath(); c.arc(x, y, r, 0, TAU); c.fill()
    }
    private static func poly(_ c: BearCtx, _ pts: [(Double, Double)], close: Bool = false) {
        c.beginPath()
        for (i, p) in pts.enumerated() { if i == 0 { c.moveTo(p.0, p.1) } else { c.lineTo(p.0, p.1) } }
        if close { c.closePath() }
        c.fill()
    }

    // MARK: props

    /// `t` seconds drives the idle motion; `progress` 0...1 drives rock cracks, sand, notebook lines.
    public static func draw(_ kind: BearPropKind, _ c: BearCtx, t: Double, progress: Double) {
        switch kind {
        case .pickaxe:
            line(c, 9, BearPaint(WOOD), [(0, 24), (0, -78)]); c.save(); c.translate(0, -80)
            c.fillStyle = BearPaint(STEEL); c.beginPath(); c.moveTo(-46, 10); c.quadTo(0, -26, 46, 10); c.quadTo(0, -8, -46, 10); c.fill()
            c.strokeStyle = BearPaint(STEEL2); c.lineWidth = 2; c.stroke(); c.restore()
        case .magnifier:
            line(c, 10, BearPaint(WOOD), [(0, 20), (-14, -26)]); c.save(); c.translate(-24, -52)
            c.strokeStyle = "#e8c35a"; c.lineWidth = 7
            c.fillStyle = "rgba(170,220,255,.28)"; c.beginPath(); c.arc(0, 0, 27, 0, TAU); c.fill(); c.stroke()
            c.strokeStyle = "rgba(255,255,255,.7)"; c.lineWidth = 3; c.beginPath(); c.arc(0, 0, 18, -2.6, -1.8); c.stroke(); c.restore()
        case .phone:
            c.save(); c.rotate(-0.15); c.fillStyle = "#1d1d26"; rr(c, -20, -74, 40, 74, 8); c.fill()
            c.fillStyle = c.linearGradient(0, -68, 0, -6, [.init(0, "#7fd0ff"), .init(1, "#b48cff")]); rr(c, -16, -68, 32, 60, 5); c.fill()
            c.fillStyle = "rgba(255,255,255,.9)"
            for i in 0..<3 {
                let on = (t * 1.6).truncatingRemainder(dividingBy: 3) > Double(i)
                if on { rr(c, i % 2 == 1 ? -12 : -2, -60 + Double(i) * 16, 14, 9, 4); c.fill() }
            }
            c.restore()
        case .notebook:
            c.save(); c.rotate(0.1); c.fillStyle = "#fff6e6"; rr(c, -30, -64, 56, 70, 5); c.fill()
            c.strokeStyle = "#d8c7a8"; c.lineWidth = 2
            for i in 0..<4 {
                let fi = Double(i)
                c.beginPath(); c.moveTo(-22, -48 + fi * 14); c.lineTo(-22 + 40 * clamp(progress * 4 - fi, 0, 1), -48 + fi * 14); c.stroke()
            }
            c.fillStyle = "#ff7aa8"; c.fillRect(-30, -64, 6, 70); c.restore()
            let w = sin(t * 9) * 4
            line(c, 6, "#ffd166", [(18 + w, -6), (34 + w, -46)])
        case .wrench:
            c.save(); c.rotate(sin(t * 3) * 0.35); line(c, 11, BearPaint(STEEL2), [(0, 16), (0, -58)]); c.translate(0, -70)
            c.fillStyle = BearPaint(STEEL); c.beginPath(); c.arc(0, 0, 19, 0, TAU); c.fill()
            c.fillStyle = "#1b1422"; c.fillRect(-7, -22, 14, 18); c.restore()
        case .laptop:
            c.save(); c.translate(-14, -8); c.fillStyle = "#c7ccd8"; rr(c, -36, -6, 74, 8, 3); c.fill()
            c.fillStyle = "#2a2f3d"; c.save(); c.translate(-34, -6); c.rotate(-0.12)
            rr(c, 0, -48, 70, 48, 4); c.fill(); c.fillStyle = "#7cf2c8"
            for i in 0..<4 {
                let w = 10 + (Double(i * 37) + floor(t * 4)).truncatingRemainder(dividingBy: 40)
                c.fillRect(8, -40 + Double(i) * 9, w, 3)
            }
            c.restore(); c.restore()
        case .headphones:
            break
        case .hourglass:
            let s = clamp(progress, 0, 1)
            c.save(); c.translate(0, -40); c.fillStyle = BearPaint(WOOD); c.fillRect(-24, -42, 48, 7); c.fillRect(-24, 35, 48, 7)
            c.fillStyle = "rgba(220,240,255,.35)"
            poly(c, [(-18, -35), (18, -35), (3, 0), (18, 35), (-18, 35), (-3, 0)], close: true)
            c.fillStyle = "#ffd166"; let top = (1 - s) * 30
            poly(c, [(-3 - top * 0.5, -top), (3 + top * 0.5, -top), (2, -1), (-2, -1)])
            let b = s * 30, k = min(1, b / 12 + 0.2)
            poly(c, [(-16 * k, 35), (16 * k, 35), (0, 35 - b * 0.8)])
            if s < 1 { c.fillRect(-1, 0, 2, 35 - b * 0.8) }
            c.restore()
        case .envelope:
            c.save(); c.rotate(-0.2); c.fillStyle = "#fff3e0"; rr(c, -34, -52, 68, 46, 4); c.fill()
            line(c, 3, "#d9b98f", [(-34, -52), (0, -26), (34, -52)])
            c.fillStyle = "#ff4f8b"; disc(c, 0, -28, 6); c.restore()
        case .basket:
            c.save(); c.translate(0, -30); line(c, 5, BearPaint(WOOD), [(-26, 0), (0, -34), (26, 0)])
            c.fillStyle = "#c8955a"; poly(c, [(-34, 0), (34, 0), (26, 30), (-26, 30)])
            c.fillStyle = "#ff6b6b"; disc(c, -10, -4, 9); c.fillStyle = "#7cf2c8"; disc(c, 10, -6, 8); c.restore()
        case .dumbbell:
            let y = -30 - 10 * abs(sin(t * 2.2))
            line(c, 6, BearPaint(STEEL2), [(-30, y), (30, y)])
            c.fillStyle = "#2a2f3d"
            for s in [-1.0, 1.0] { rr(c, s * 30 - 7, y - 16, 14, 32, 4); c.fill() }
        case .map:
            c.save(); c.rotate(-0.1)
            let cols: [BearPaint] = ["#f6e7c8", "#efdcb6", "#f6e7c8"]
            for i in 0..<3 {
                let fi = Double(i)
                c.fillStyle = cols[i]
                poly(c, [(-42 + fi * 28, -66 + Double(i % 2) * 4), (-14 + fi * 28, -66 + Double((i + 1) % 2) * 4),
                         (-14 + fi * 28, -6 + Double((i + 1) % 2) * 4), (-42 + fi * 28, -6 + Double(i % 2) * 4)])
            }
            line(c, 3, "#ff4f8b", [(-30, -20), (-12, -44), (10, -30), (28, -54)])
            c.fillStyle = "#ff4f8b"; disc(c, 28, -54, 5); c.restore()
        case .umbrella:
            line(c, 5, BearPaint(INK), [(0, 20), (0, -60)])
            c.fillStyle = "#4fb3ff"; c.beginPath(); c.moveTo(-52, -56); c.quadTo(0, -118, 52, -56)
            for i in 0..<4 { let fi = Double(i); c.quadTo(39 - fi * 26, -66, 26 - fi * 26, -56) }
            c.fill()
        case .clipboard:
            c.save(); c.rotate(-0.08); c.fillStyle = BearPaint(WOOD); rr(c, -30, -70, 60, 78, 6); c.fill()
            c.fillStyle = "#fffaf0"; rr(c, -24, -62, 48, 64, 3); c.fill()
            c.fillStyle = BearPaint(STEEL2); rr(c, -12, -76, 24, 12, 3); c.fill()
            c.strokeStyle = "#cbbfa8"; c.lineWidth = 2.5
            for i in 0..<3 { let fi = Double(i); c.beginPath(); c.moveTo(-16, -48 + fi * 14); c.lineTo(14, -48 + fi * 14); c.stroke() }
            c.fillStyle = "#7cf2c8"; rr(c, -16, -10, 32, 8, 4); c.fill(); c.restore()
        case .book:
            c.save(); c.translate(0, -36); let f = sin(t * 1.3) * 0.2
            c.fillStyle = "#5b6cff"; rr(c, -40, -24, 80, 50, 4); c.fill()
            c.fillStyle = "#fffaf0"
            c.beginPath(); c.moveTo(0, -20); c.quadTo(-18, -26 - 6 * f, -36, -20); c.lineTo(-36, 20); c.quadTo(-18, 14, 0, 20); c.closePath(); c.fill()
            c.beginPath(); c.moveTo(0, -20); c.quadTo(18, -26 + 6 * f, 36, -20); c.lineTo(36, 20); c.quadTo(18, 14, 0, 20); c.closePath(); c.fill()
            c.restore()
        case .broom:
            c.save(); c.rotate(sin(t * 4) * 0.3); line(c, 7, BearPaint(WOOD), [(0, 20), (0, -50)])
            c.fillStyle = "#e8c35a"; poly(c, [(-8, -50), (8, -50), (22, -88), (-22, -88)]); c.restore()
        case .telescope:
            c.save(); c.rotate(-0.7 + sin(t * 0.6) * 0.1); c.fillStyle = "#b9a37a"; rr(c, -8, -70, 16, 70, 4); c.fill()
            c.fillStyle = "#e8c35a"; rr(c, -11, -82, 22, 18, 4); c.fill(); c.restore()
        case .gem:
            c.save(); c.translate(0, -30)
            c.fillStyle = c.linearGradient(-20, -20, 20, 20, [.init(0, "#bff7ff"), .init(1, "#4fb3ff")])
            poly(c, [(-22, -6), (-10, -22), (10, -22), (22, -6), (0, 24)], close: true)
            c.strokeStyle = "rgba(255,255,255,.8)"; c.lineWidth = 2; c.stroke(); c.restore()
        }
    }

    // MARK: costumes

    public static func costume(_ w: BearCostume, _ c: BearCtx, t: Double, scale s: Double = 1) {
        switch w {
        case .headphones:
            c.save(); c.scale(s, s); c.strokeStyle = "#2a2f3d"; c.lineWidth = 12
            c.beginPath(); c.arc(0, -6, 118, Double.pi * 1.08, Double.pi * 1.92); c.stroke()
            for x in [-1.0, 1.0] {
                c.fillStyle = "#ff7ad9"; rr(c, x * 112 - 14, -30, 28, 52, 12); c.fill()
                c.fillStyle = "#2a2f3d"; rr(c, x * 112 - 6, -24, 12, 40, 6); c.fill()
            }
            c.restore()
        case .headset:
            costume(.headphones, c, t: t, scale: 0.98)
            line(c, 6, "#2a2f3d", [(-110, 10), (-90, 58), (-46, 66)])
            c.fillStyle = "#ff3d9a"; disc(c, -44, 66, 8)
        case .earmuffs:
            c.strokeStyle = "#e9e2f5"; c.lineWidth = 10; c.beginPath(); c.arc(0, -40, 100, Double.pi * 1.1, Double.pi * 1.9); c.stroke()
            for x in [-1.0, 1.0] {
                c.fillStyle = "#ffffff"; disc(c, x * 82, -74, 34)
                c.fillStyle = "#d9d2ea"
                for i in 0..<10 { let a = Double(i) / 10 * TAU; disc(c, x * 82 + cos(a) * 30, -74 + sin(a) * 30, 7) }
            }
        case .nightcap:
            c.save(); c.translate(-10, -92); c.rotate(-0.25); c.fillStyle = "#5b6cff"
            c.beginPath(); c.moveTo(-70, 10); c.quadTo(-10, -70, 90, -40 + 6 * sin(t * 1.3)); c.quadTo(10, -20, 70, 10); c.fill()
            c.fillStyle = "#e9e2f5"; rr(c, -76, 2, 152, 18, 9); c.fill(); disc(c, 94, -40 + 6 * sin(t * 1.3), 13); c.restore()
        case .visor:
            c.fillStyle = "rgba(124,242,200,.22)"; rr(c, -86, -34, 172, 48, 22); c.fill()
            c.strokeStyle = "#7cf2c8"; c.lineWidth = 4; c.stroke()
            let x = -70 + (t * 90).truncatingRemainder(dividingBy: 140)
            c.fillStyle = "rgba(124,242,200,.55)"; c.fillRect(x, -30, 8, 40)
            line(c, 5, BearPaint(STEEL2), [(0, -98), (0, -136)])
            c.fillStyle = sin(t * 6) > 0 ? "#ff4d4d" : "#7cf2c8"; disc(c, 0, -140, 8)
            c.fillStyle = BearPaint(STEEL2)
            for p in [(-96.0, 30.0), (96, 30), (-60, -80), (60, -80)] { disc(c, p.0, p.1, 5) }
        case .helmet:
            c.fillStyle = "#b8c2d4"; c.beginPath(); c.ellipse(0, -58, 116, 62, 0, Double.pi, TAU); c.fill()
            c.fillStyle = BearPaint(STEEL2); rr(c, -118, -62, 236, 14, 7); c.fill()
            c.fillStyle = "#ff3d9a"; c.beginPath(); c.moveTo(-8, -118); c.quadTo(30, -160 - 6 * sin(t * 2), 70, -150); c.quadTo(30, -130, 8, -112); c.fill()
        case .shades:
            c.fillStyle = "#14101c"
            for x in [-42.0, 42.0] { rr(c, x - 26, -22, 52, 30, 10); c.fill() }
            line(c, 5, "#14101c", [(-16, -12), (16, -12)])
            c.fillStyle = "rgba(255,122,217,.6)"; c.fillRect(-60, -18, 10, 4); c.fillRect(24, -18, 10, 4)
        case .bowtie:
            c.save(); c.translate(0, 104); c.fillStyle = "#ff3d9a"
            poly(c, [(0, 0), (-30, -16), (-30, 16)], close: true)
            poly(c, [(0, 0), (30, -16), (30, 16)], close: true)
            disc(c, 0, 0, 8); c.restore()
        case .shield:
            c.save(); c.translate(-120, 70); c.fillStyle = "#5b6cff"
            c.beginPath(); c.moveTo(-34, -40); c.lineTo(34, -40); c.lineTo(34, 0); c.quadTo(34, 34, 0, 50); c.quadTo(-34, 34, -34, 0); c.closePath(); c.fill()
            c.strokeStyle = "#ffd166"; c.lineWidth = 5; c.stroke(); c.fillStyle = "#ffd166"; disc(c, 0, 0, 10); c.restore()
        case .cracks:
            line(c, 3, "rgba(40,40,48,.7)", [(-40, -90), (-28, -50), (-44, -20), (-30, 10)])
            line(c, 3, "rgba(40,40,48,.7)", [(60, 40), (44, 66), (58, 90)])
        }
    }

    // MARK: tokens (orbit satellites)

    /// A satellite: dark disc, prop silhouette, progress ring in the state colour. `dim` 0...1 fades it (alpha =
    /// 1 - dim * 0.6, like the board); `nowMs` drives the pulse of an `alert` ring.
    public static func token(_ c: BearCtx, x: Double, y: Double, r: Double, prop: BearPropKind, progress: Double?,
                             col: String = "#b388ff", dim: Double = 0, alert: Bool = false, nowMs: Double = 0) {
        c.save(); c.translate(x, y); c.globalAlpha = 1 - dim * 0.6
        c.fillStyle = "rgba(20,14,30,.92)"; c.beginPath(); c.arc(0, 0, r, 0, TAU); c.fill()
        c.strokeStyle = "rgba(255,255,255,.14)"; c.lineWidth = r * 0.1; c.stroke()
        if let progress {
            c.strokeStyle = BearPaint(col); c.lineWidth = r * 0.16; c.lineCap = .round
            c.beginPath(); c.arc(0, 0, r * 0.92, -Double.pi / 2, -Double.pi / 2 + TAU * clamp(progress, 0.02, 1)); c.stroke()
        }
        if alert {
            c.strokeStyle = "#ffd166"; c.lineWidth = r * 0.14; c.globalAlpha = 0.5 + 0.5 * sin(nowMs / 180)
            c.beginPath(); c.arc(0, 0, r * 1.12, 0, TAU); c.stroke(); c.globalAlpha = 1 - dim * 0.6
        }
        let s = r / 62
        c.save(); c.translate(0, r * 0.62); c.scale(s, s)
        if prop == .headphones { c.translate(0, -36); costume(.headphones, c, t: 0, scale: 0.7) }
        else { draw(prop, c, t: 1.2, progress: progress ?? 0.6) }
        c.restore(); c.restore()
    }
}

/// Transformations (design: sustained modes). `tint` is the board's CSS filter; `wear` the costume layers;
/// `life` scales the life layer (0 = frozen, the statue).
public enum BearForm: String, CaseIterable, Sendable {
    case bear, dreamer, mech, guardian, host, dj, muffled, statue

    public init(wire: String?) { self = wire.flatMap(BearForm.init(rawValue:)) ?? .bear }

    public struct Tint: Equatable, Sendable {
        public var saturate = 1.0, hue = 0.0, brightness = 1.0, contrast = 1.0, grayscale = 0.0
        public var isIdentity: Bool { self == Tint() }
    }

    public var tint: Tint {
        switch self {
        case .dreamer: return Tint(saturate: 0.65, hue: -12, brightness: 0.9)
        case .mech: return Tint(saturate: 0.35, brightness: 1.05, contrast: 1.05)
        case .muffled: return Tint(saturate: 0.8)
        case .statue: return Tint(brightness: 0.85, contrast: 1.1, grayscale: 1)
        default: return Tint()
        }
    }
    public var wear: [BearCostume] {
        switch self {
        case .bear: return []
        case .dreamer: return [.nightcap]
        case .mech: return [.visor]
        case .guardian: return [.helmet, .shield]
        case .host: return [.headset, .bowtie]
        case .dj: return [.headphones, .shades]
        case .muffled: return [.earmuffs]
        case .statue: return [.cracks]
        }
    }
    public var life: Double {
        switch self {
        case .dreamer: return 0.6
        case .mech: return 0.8
        case .guardian: return 0.9
        case .dj: return 1.2
        case .muffled: return 0.8
        case .statue: return 0
        default: return 1
        }
    }
    public var fx: String? { self == .dreamer ? "zzz" : self == .dj ? "notes" : nil }
    public var ring: String? {
        switch self {
        case .dreamer, .guardian: return "#5b6cff"
        case .mech: return "#7cf2c8"
        case .host: return "#4fb3ff"
        case .dj: return "#ff7ad9"
        case .muffled: return "#9aa0b8"
        case .statue: return "#6b6b78"
        case .bear: return nil
        }
    }
}
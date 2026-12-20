import CoreGraphics
import Foundation
import SwiftUI

// feature: face.scene
// 3D bubble tokens, Ring treatment (contract: "Orbit tokens: 3D bubbles, Ring treatment"). A line-for-line port of
// docs/plans/assets/2026-10-22-bear-body-language/bubbles.js (`bubble`, `pop`, `T.ring`, `orbit`) onto BearCtx.
// 2D gradients and clips only (the Watch draws this with Plush, no Metal). The golden test
// (BearBubblesParityTests + lib/bear-face/gen_bear_bubbles_golden.js) compares every op's anchors with the JS.

/// How long a task has been on the board and, once done, how long ago it finished (drives spawn and pop).
public struct BearTaskAge: Equatable, Sendable {
    public var age: Double
    public var popAge: Double?
    public init(age: Double = 99, popAge: Double? = nil) { self.age = age; self.popAge = popAge }
}

public enum BearBubble {
    typealias RGB = (Double, Double, Double)
    static let TAU = BearPropKit.TAU
    static let mouth = (x: 180.0, y: 236.0), paw = (x: 258.0, y: 300.0)
    static let popSeconds = 1.6

    static func color(_ s: BearTaskState) -> RGB {
        switch s {
        case .running: return (179, 136, 255)
        case .waiting: return (255, 209, 102)
        case .failed: return (255, 159, 67)
        case .done: return (124, 242, 200)
        case .queued: return (150, 140, 170)
        }
    }
    static func rgba(_ c: RGB, _ a: Double) -> BearPaint { BearPaint("rgba(\(Int(c.0)),\(Int(c.1)),\(Int(c.2)),\(a))") }
    static func backOut(_ t: Double) -> Double { let u = BearPropKit.clamp(t, 0, 1) - 1; return 1 + 2.7 * u * u * u + 1.7 * u * u }
    static func ease(_ t: Double) -> Double { BearPaw.ease(t) }
    static func lerp(_ a: Double, _ b: Double, _ t: Double) -> Double { BearPropKit.lerp(a, b, t) }

    /// Monospace advance estimate shared with the JS golden recorder (0.6 em per character).
    static func measure(_ s: String, size: Double) -> Double { Double(s.count) * size * 0.6 }

    /// One bubble at (x, y) with radius R in the caller's space. `alpha` dims the back half; `label` is the waiting caption.
    static func bubble(_ c: BearCtx, x x0: Double, y: Double, R: Double, task tk: BearScene.Task, t: Double,
                       alpha: Double = 1, label: String? = nil) {
        let st = tk.state, col = color(st)
        var r = R, dx = 0.0
        let h = BearPaw.hash(Double(tk.id.utf16.first ?? 0))
        let w = sin(t * 3.1 + h * 9), sx = 1 + 0.035 * w, sy = 1 - 0.035 * w
        if st == .waiting { r *= 1 + 0.08 * (0.5 + 0.5 * sin(t * 5)) }
        if st == .failed && sin(t * 1.7) > 0.4 { dx = sin(t * 30) * R * 0.06 }
        c.save(); c.globalAlpha = (st == .queued ? 0.45 : 1) * alpha; c.translate(x0 + dx, y); c.scale(sx, sy)
        if st == .waiting {
            c.fillStyle = c.radialGradient(0, 0, r * 0.7, 0, 0, r * 1.7, [.init(0, "rgba(255,209,102,0.4)"), .init(1, "rgba(255,209,102,0)")])
            c.beginPath(); c.arc(0, 0, r * 1.7, 0, TAU); c.fill()
        }
        c.fillStyle = "rgba(0,0,0,.18)"; c.beginPath(); c.ellipse(r * 0.08, r * 1.05, r * 0.6, r * 0.12, 0, 0, TAU); c.fill()
        c.fillStyle = c.radialGradient(-r * 0.3, -r * 0.35, r * 0.05, 0, 0, r,
                                       [.init(0, "rgba(255,255,255,.16)"), .init(0.65, rgba(col, 0.10).cssString),
                                        .init(1, rgba(col, 0.38).cssString)])
        c.beginPath(); c.arc(0, 0, r, 0, TAU); c.fill()
        c.save(); c.beginPath(); c.arc(0, 0, r * 0.95, 0, TAU); c.clip()
        if let prog = tk.progress, st != .queued, st != .done {
            let lvl = r - 2 * r * prog
            c.fillStyle = c.linearGradient(0, lvl, 0, r, [.init(0, rgba(col, 0.45).cssString), .init(1, rgba(col, 0.22).cssString)])
            c.beginPath(); c.moveTo(-r, r)
            for i in 0...18 { let xx = -r + Double(i) / 18 * 2 * r; c.lineTo(xx, lvl + sin(xx / r * 3.2 + t * 3) * r * 0.07) }
            c.lineTo(r, r); c.closePath(); c.fill()
            c.strokeStyle = "rgba(255,255,255,0.35)"; c.lineWidth = max(1, r * 0.03); c.beginPath()
            for i in 0...18 {
                let xx = -r + Double(i) / 18 * 2 * r, yy = lvl + sin(xx / r * 3.2 + t * 3) * r * 0.07
                if i > 0 { c.lineTo(xx, yy) } else { c.moveTo(xx, yy) }
            }
            c.stroke()
        }
        if st == .failed {
            for i in 0..<6 {
                let fi = Double(i)
                c.fillStyle = "rgba(210,200,220,.16)"; c.beginPath()
                c.arc(cos(fi * 1.3 + t * 0.5) * r * 0.45, sin(fi * 2.1 + t * 0.4) * r * 0.42, r * 0.42, 0, TAU); c.fill()
            }
        }
        c.save(); let ps = r / 95; c.translate(0, r * 0.5); c.scale(ps, ps)
        let prop = st == .done ? BearPropKind.gem : tk.act.tokenProp
        if prop == .headphones { c.translate(0, -40); BearPropKit.costume(.headphones, c, t: 0, scale: 0.7) }
        else { BearPropKit.draw(prop, c, t: st == .running ? t : 0, progress: tk.progress ?? 0.5) }
        c.restore()
        c.restore()
        c.strokeStyle = c.conicGradient(t * 0.6 + h, 0, 0, ["rgba(255,120,200,.26)", "rgba(120,220,255,.24)", "rgba(255,240,140,.22)",
                                                              "rgba(160,255,200,.22)", "rgba(255,120,200,.26)"].enumerated().map { .init(Double($0.offset) / 4, $0.element) })
        c.lineWidth = r * 0.13; c.beginPath(); c.arc(0, 0, r * 0.88, 0, TAU); c.stroke()
        c.strokeStyle = rgba(col, 0.95); c.lineWidth = max(1.2, r * 0.055); c.beginPath(); c.arc(0, 0, r, 0, TAU); c.stroke()
        c.fillStyle = "rgba(255,255,255,.9)"; c.beginPath(); c.ellipse(-r * 0.42, -r * 0.5, r * 0.25, r * 0.13, -0.7, 0, TAU); c.fill()
        c.fillStyle = "rgba(255,255,255,.55)"; c.beginPath(); c.arc(r * 0.52, r * 0.4, r * 0.075, 0, TAU); c.fill()
        if st == .failed {
            BearPropKit.line(c, max(1, r * 0.05), "rgba(255,255,255,.75)", [(r * 0.2, -r * 0.92), (r * 0.05, -r * 0.5), (r * 0.28, -r * 0.25), (r * 0.12, r * 0.05)])
        }
        c.restore()
        if let txt = label, !txt.isEmpty {
            c.save()
            let size = max(9, r * 0.42), w2 = measure(txt, size: size) + 12
            let x = BearPropKit.clamp(x0, w2 / 2 + 2, 358 - w2 / 2)
            c.fillStyle = "rgba(20,14,30,.85)"; c.beginPath(); c.roundRect(x - w2 / 2, y + r * 1.2, w2, r * 0.66, r * 0.33); c.fill()
            c.fillStyle = rgba(col, 1); c.fillText(txt, x, y + r * 1.53, size: size, weight: .bold, center: true)
            c.restore()
        }
    }

    /// The pop of a finished bubble: ring + droplets over 0.55 s, then its gem flies to the paw and fades by 1.6 s.
    static func pop(_ c: BearCtx, x: Double, y: Double, R: Double, age: Double, target: (x: Double, y: Double)) {
        let col = color(.done)
        c.save()
        if age < 0.55 {
            let k = age / 0.55
            c.strokeStyle = rgba((255, 255, 255), 0.85 * (1 - k)); c.lineWidth = R * 0.08 * (1 - k) + 1
            c.beginPath(); c.arc(x, y, R * (1 + 0.7 * k), 0, TAU); c.stroke()
            for i in 0..<10 {
                let a = Double(i) / 10 * TAU + 0.3, d = R * (1 + 1.6 * ease(k))
                c.fillStyle = rgba(i % 2 == 1 ? col : (200, 230, 255), 1 - k)
                c.beginPath(); c.arc(x + cos(a) * d, y + sin(a) * d, R * 0.11 * (1 - k * 0.6), 0, TAU); c.fill()
            }
        }
        if age < popSeconds {
            let k = ease(BearPropKit.clamp((age - 0.1) / 0.8, 0, 1))
            let gx = lerp(x, target.x, k), gy = lerp(y, target.y, k) - sin(k * Double.pi) * 40
            c.globalAlpha = 1 - BearPropKit.clamp((age - 1.1) / 0.5, 0, 1)
            c.translate(gx, gy); let s = R / 48; c.scale(s, s); c.translate(0, 24)
            BearPropKit.draw(.gem, c, t: 0, progress: 0.5)
        }
        c.restore()
    }

    /// Ring placement + draw of one half (`back`: behind the bear, 60% opacity) of the orbit. `angle` is the phase
    /// (t·spd in the reference); `now` drives the wobble, swell and spawn easing.
    static func orbit(_ c: BearCtx, scene s: BearScene, angle: Double, lod: BearSceneLOD, back: Bool, now: Double,
                      ages: [String: BearTaskAge]) {
        func age(_ t: BearScene.Task) -> BearTaskAge { ages[t.id] ?? BearTaskAge() }
        let live = s.tasks.filter { t in
            guard t.state == .done else { return true }
            if let p = age(t).popAge { return p < popSeconds }
            return false
        }
        let show = Array(live.prefix(lod.maxTokens)), n = show.count
        if n == 0 { return }
        let R0 = lod == .tiny ? 58.0 : lod == .mid ? 42.0 : 30.0
        struct Item { var tk: BearScene.Task; var x: Double, y: Double, z: Double, R: Double, popAge: Double?; var i: Int }
        var items: [Item] = show.enumerated().map { i, tk in
            let a = angle + Double(i) / Double(n) * TAU, sn = sin(a)
            var x = 180 + cos(a) * 160, y = 200 + sn * 46 - cos(a) * 16, z = sn
            if lod == .tiny { x = 180 + (x - 180) * 0.74; y = 200 + (y - 200) * 0.74 }
            var R = R0 * lerp(0.72, 1.1, (z + 1) / 2)
            if tk.state == .waiting { R *= 1.18; z = max(z, 0.4) }
            let ag = age(tk)
            if ag.age < 0.8 {
                let k = ag.age / 0.8
                x = lerp(mouth.x, x, ease(k)); y = lerp(mouth.y, y, ease(k)); z = 1
                R *= backOut(k) * lerp(0.3, 1, k)
            }
            return Item(tk: tk, x: x, y: y, z: z, R: R, popAge: ag.popAge, i: i)
        }
        items.sort { $0.z != $1.z ? $0.z < $1.z : $0.i < $1.i }
        for it in items where back == (it.z < 0) {
            if let p = it.popAge, p >= 0 { pop(c, x: it.x, y: it.y, R: it.R, age: p, target: paw); continue }
            let label = lod == .full && it.tk.state == .waiting ? it.tk.label : nil
            bubble(c, x: it.x, y: it.y, R: it.R, task: it.tk, t: now, alpha: it.z < 0 ? 0.6 : 1, label: label)
        }
        let extra = live.count - n + s.more
        if !back && extra > 0 {
            c.save(); c.fillStyle = "#e9e2f5"
            c.fillText("+\(extra)", 330, 60, size: R0 * 0.8, weight: .bold, center: true, baseline: true)
            c.restore()
        }
    }
}

extension BearPaint {
    /// The CSS text of a plain colour paint (gradient stops are CSS strings).
    var cssString: String { if case .css(let s) = kind { return s } else { return "#000" } }
}
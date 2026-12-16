import CoreGraphics
import Foundation
import SwiftUI

// A tiny Canvas2D-shaped recorder (save/restore, translate/rotate/scale, paths, fill/stroke, gradients) so the prop
// kit in BearProps.swift is a line-for-line port of props.js / forms.js. Drawing is recorded into `BearOp`s (paths
// already in the target space) and replayed into a SwiftUI GraphicsContext by `GraphicsContext.drawBear`. Native
// SwiftUI drawing only (Watch-safe: no withCGContext, no Metal). The JS side of the golden test records the same
// anchors from the reference JS (Tests/.../Fixtures/gen_bear_props_golden.js).

public struct BearPaint: Equatable, ExpressibleByStringLiteral {
    public struct Stop: Equatable { public var at: Double; public var color: String
        public init(_ at: Double, _ color: String) { self.at = at; self.color = color } }
    public enum Kind: Equatable {
        case css(String), linear(CGPoint, CGPoint, [Stop])
        /// Two-circle radial (canvas `createRadialGradient`); replayed concentric on the outer circle's centre.
        case radial(CGPoint, Double, CGPoint, Double, [Stop])
        /// Canvas `createConicGradient(angle, x, y)`.
        case conic(CGPoint, Double, [Stop])
    }
    public var kind: Kind
    public init(stringLiteral value: String) { kind = .css(value) }
    public init(_ css: String) { kind = .css(css) }
    public init(kind: Kind) { self.kind = kind }
    public static func radial(_ x0: Double, _ y0: Double, _ r0: Double, _ x1: Double, _ y1: Double, _ r1: Double, _ stops: [Stop]) -> BearPaint {
        BearPaint(kind: .radial(CGPoint(x: x0, y: y0), r0, CGPoint(x: x1, y: y1), r1, stops))
    }
    public static func conic(_ angle: Double, _ x: Double, _ y: Double, _ stops: [Stop]) -> BearPaint {
        BearPaint(kind: .conic(CGPoint(x: x, y: y), angle, stops))
    }
    public static func linear(_ x0: Double, _ y0: Double, _ x1: Double, _ y1: Double, _ stops: [Stop]) -> BearPaint {
        BearPaint(kind: .linear(CGPoint(x: x0, y: y0), CGPoint(x: x1, y: y1), stops))
    }
}

public struct BearOp {
    public enum Kind { case fill, stroke, text }
    public var kind: Kind
    public var path = Path()
    public var paint: BearPaint = "#000"
    public var ctm = CGAffineTransform.identity
    public var alpha = 1.0
    public var lineWidth = 1.0
    public var cap: CGLineCap = .butt
    public var join: CGLineJoin = .miter
    /// Transformed key points of every path call since `beginPath` (the golden test compares these).
    public var anchors: [Double] = []
    public var text: String?
    public var textSize = 12.0
    public var textWeight: Font.Weight = .regular
    public var textCenter = false
    /// Anchor the text's baseline side (canvas `alphabetic`) instead of its vertical middle.
    public var textBaseline = false
    /// Clip paths (device space) active when the op was recorded; replay intersects them.
    public var clips: [Path] = []
    /// Ids of `clips` (one per `clip()` call) so replay clips once for a run of ops sharing them.
    public var clipIDs: [Int] = []
    public var textAt = CGPoint.zero
}

public final class BearCtx {
    struct State {
        var ctm = CGAffineTransform.identity
        var fill: BearPaint = "#000", stroke: BearPaint = "#000"
        var lineWidth = 1.0, alpha = 1.0
        var cap: CGLineCap = .butt, join: CGLineJoin = .miter
        var clips: [Path] = []
        var clipIDs: [Int] = []
    }
    var s = State()
    var stack: [State] = []
    public private(set) var ops: [BearOp] = []
    private var path = Path()
    private var hasPoint = false
    private var anchors: [Double] = []

    public init() {}

    public var fillStyle: BearPaint { get { s.fill } set { s.fill = newValue } }
    public var strokeStyle: BearPaint { get { s.stroke } set { s.stroke = newValue } }
    public var lineWidth: Double { get { s.lineWidth } set { s.lineWidth = newValue } }
    public var lineCap: CGLineCap { get { s.cap } set { s.cap = newValue } }
    public var lineJoin: CGLineJoin { get { s.join } set { s.join = newValue } }
    public var globalAlpha: Double { get { s.alpha } set { s.alpha = newValue } }
    public var transform: CGAffineTransform { s.ctm }

    public func save() { stack.append(s) }
    public func restore() { if let t = stack.popLast() { s = t } }
    public func translate(_ x: Double, _ y: Double) { s.ctm = CGAffineTransform(translationX: x, y: y).concatenating(s.ctm) }
    public func rotate(_ a: Double) { s.ctm = CGAffineTransform(rotationAngle: a).concatenating(s.ctm) }
    public func scale(_ x: Double, _ y: Double) { s.ctm = CGAffineTransform(scaleX: x, y: y).concatenating(s.ctm) }

    private func T(_ x: Double, _ y: Double) -> CGPoint { CGPoint(x: x, y: y).applying(s.ctm) }
    private func note(_ p: CGPoint) { anchors.append(Double(p.x)); anchors.append(Double(p.y)) }

    public func beginPath() { path = Path(); hasPoint = false; anchors = [] }
    public func closePath() { path.closeSubpath() }
    public func moveTo(_ x: Double, _ y: Double) { let p = T(x, y); path.move(to: p); hasPoint = true; note(p) }
    public func lineTo(_ x: Double, _ y: Double) {
        let p = T(x, y)
        if hasPoint { path.addLine(to: p) } else { path.move(to: p); hasPoint = true }
        note(p)
    }
    public func quadTo(_ cx: Double, _ cy: Double, _ x: Double, _ y: Double) {
        let c = T(cx, cy), p = T(x, y)
        if !hasPoint { path.move(to: c); hasPoint = true }
        path.addQuadCurve(to: p, control: c)
        note(c); note(p)
    }

    /// Canvas `ellipse` / `arc` (angles increase clockwise on screen, y down).
    public func ellipse(_ x: Double, _ y: Double, _ rx: Double, _ ry: Double, _ rot: Double, _ a0: Double, _ a1: Double) {
        let tau = Double.pi * 2
        var d = a1 - a0
        if d >= tau { d = tau } else if d < 0 { d = (d.truncatingRemainder(dividingBy: tau) + tau).truncatingRemainder(dividingBy: tau) }
        let cr = cos(rot), sr = sin(rot)
        func pt(_ th: Double) -> (Double, Double) {
            let ex = rx * cos(th), ey = ry * sin(th)
            return (x + ex * cr - ey * sr, y + ex * sr + ey * cr)
        }
        func tan(_ th: Double) -> (Double, Double) {
            let ex = -rx * sin(th), ey = ry * cos(th)
            return (ex * cr - ey * sr, ex * sr + ey * cr)
        }
        let start = pt(a0)
        let sp = T(start.0, start.1)
        if hasPoint { path.addLine(to: sp) } else { path.move(to: sp); hasPoint = true }
        let n = max(1, Int((d / (Double.pi / 2)).rounded(.up)))
        let step = d / Double(n), k = 4.0 / 3.0 * Foundation.tan(step / 4)
        var th = a0
        for _ in 0..<n {
            let p0 = pt(th), t0 = tan(th), p1 = pt(th + step), t1 = tan(th + step)
            path.addCurve(to: T(p1.0, p1.1), control1: T(p0.0 + k * t0.0, p0.1 + k * t0.1),
                          control2: T(p1.0 - k * t1.0, p1.1 - k * t1.1))
            th += step
        }
        let end = pt(a0 + d)
        note(T(x, y)); note(sp); note(T(end.0, end.1))
    }
    public func arc(_ x: Double, _ y: Double, _ r: Double, _ a0: Double, _ a1: Double) { ellipse(x, y, r, r, 0, a0, a1) }

    private func corners(_ x: Double, _ y: Double, _ w: Double, _ h: Double) {
        note(T(x, y)); note(T(x + w, y)); note(T(x + w, y + h)); note(T(x, y + h))
    }
    public func roundRect(_ x: Double, _ y: Double, _ w: Double, _ h: Double, _ r: Double) {
        let rect = CGRect(x: x, y: y, width: w, height: h)
        path.addPath(Path(roundedRect: rect, cornerRadius: max(0, min(r, abs(w) / 2, abs(h) / 2))).applying(s.ctm))
        corners(x, y, w, h)
        hasPoint = false
    }

    // MARK: gradients

    public func radialGradient(_ x0: Double, _ y0: Double, _ r0: Double, _ x1: Double, _ y1: Double, _ r1: Double, _ stops: [BearPaint.Stop]) -> BearPaint {
        .radial(x0, y0, r0, x1, y1, r1, stops)
    }
    public func conicGradient(_ angle: Double, _ x: Double, _ y: Double, _ stops: [BearPaint.Stop]) -> BearPaint {
        .conic(angle, x, y, stops)
    }

    /// Intersects the clip with the current path (until the enclosing `restore`).
    public func clip() { s.clips.append(path); clipSeq += 1; s.clipIDs.append(clipSeq) }
    private var clipSeq = 0

    public func linearGradient(_ x0: Double, _ y0: Double, _ x1: Double, _ y1: Double, _ stops: [BearPaint.Stop]) -> BearPaint {
        .linear(x0, y0, x1, y1, stops)
    }

    // MARK: painting

    private func emit(_ kind: BearOp.Kind, _ paint: BearPaint, _ p: Path, _ anchors: [Double]) {
        var op = BearOp(kind: kind)
        op.path = p; op.paint = paint; op.ctm = s.ctm; op.alpha = s.alpha; op.clips = s.clips; op.clipIDs = s.clipIDs
        let sc = abs(s.ctm.a * s.ctm.d - s.ctm.b * s.ctm.c).squareRoot()
        op.lineWidth = s.lineWidth * sc; op.cap = s.cap; op.join = s.join; op.anchors = anchors
        ops.append(op)
    }
    public func fill() { emit(.fill, s.fill, path, anchors) }
    public func stroke() { emit(.stroke, s.stroke, path, anchors) }
    public func fillRect(_ x: Double, _ y: Double, _ w: Double, _ h: Double) {
        let saved = anchors
        anchors = []; corners(x, y, w, h)
        emit(.fill, s.fill, Path(CGRect(x: x, y: y, width: w, height: h)).applying(s.ctm), anchors)
        anchors = saved
    }

    /// Text (the orbit's +N, the flag's number). `size` is in the current space; mono bold like the board.
    public func fillText(_ str: String, _ x: Double, _ y: Double, size: Double, weight: Font.Weight = .bold, center: Bool = false,
                         baseline: Bool = false) {
        var op = BearOp(kind: .text)
        op.text = str; op.paint = s.fill; op.ctm = s.ctm; op.alpha = s.alpha; op.clips = s.clips; op.clipIDs = s.clipIDs; op.textBaseline = baseline
        op.textSize = size * abs(s.ctm.a * s.ctm.d - s.ctm.b * s.ctm.c).squareRoot()
        op.textWeight = weight; op.textCenter = center; op.textAt = T(x, y)
        ops.append(op)
    }
}

// MARK: - replay

enum BearColor {
    nonisolated(unsafe) private static var cache: [String: Color] = [:]
    private static let lock = NSLock()

    static func color(_ css: String) -> Color {
        lock.lock(); defer { lock.unlock() }
        if let c = cache[css] { return c }
        let c = parse(css)
        if cache.count < 512 { cache[css] = c }
        return c
    }

    static func parse(_ css: String) -> Color {
        let s = css.trimmingCharacters(in: .whitespaces)
        if s.hasPrefix("#") {
            var t = String(s.dropFirst())
            if t.count == 3 { t = t.map { "\($0)\($0)" }.joined() }
            if t.count == 8, let v = UInt64(t, radix: 16) {
                return Color(.sRGB, red: Double((v >> 24) & 0xff) / 255, green: Double((v >> 16) & 0xff) / 255,
                             blue: Double((v >> 8) & 0xff) / 255, opacity: Double(v & 0xff) / 255)
            }
            if t.count == 6, let v = UInt32(t, radix: 16) { return BearPalette.hex(v) }
            return .clear
        }
        if s.hasPrefix("rgba(") || s.hasPrefix("rgb(") {
            let body = s.drop(while: { $0 != "(" }).dropFirst().dropLast()
            let n = body.split(separator: ",").map { Double($0.trimmingCharacters(in: .whitespaces)) ?? 0 }
            if n.count >= 3 { return Color(.sRGB, red: n[0] / 255, green: n[1] / 255, blue: n[2] / 255, opacity: n.count > 3 ? n[3] : 1) }
        }
        return .clear
    }
}

extension GraphicsContext {
    func shading(_ paint: BearPaint, ctm: CGAffineTransform) -> GraphicsContext.Shading {
        switch paint.kind {
        case .css(let c): return .color(BearColor.color(c))
        case .linear(let a, let b, let stops):
            let g = Gradient(stops: stops.map { .init(color: BearColor.color($0.color), location: $0.at) })
            return .linearGradient(g, startPoint: a.applying(ctm), endPoint: b.applying(ctm))
        case .radial(_, let r0, let c1, let r1, let stops):
            let g = Gradient(stops: stops.map { .init(color: BearColor.color($0.color), location: $0.at) })
            let k = abs(ctm.a * ctm.d - ctm.b * ctm.c).squareRoot()
            return .radialGradient(g, center: c1.applying(ctm), startRadius: r0 * k, endRadius: max(r1 * k, 0.01))
        case .conic(let c, let angle, let stops):
            let g = Gradient(stops: stops.map { .init(color: BearColor.color($0.color), location: $0.at) })
            return .conicGradient(g, center: c.applying(ctm), angle: .radians(angle))
        }
    }

    /// Replays recorded ops (already in this context's space).
    public func drawBear(_ ops: [BearOp]) {
        var clipped = self, clippedIDs: [Int] = []
        for op in ops {
            if op.clipIDs != clippedIDs {
                clipped = self
                for clip in op.clips { clipped.clip(to: clip) }
                clippedIDs = op.clipIDs
            }
            var g = clipped
            g.opacity *= op.alpha
            switch op.kind {
            case .fill:
                g.fill(op.path, with: g.shading(op.paint, ctm: op.ctm))
            case .stroke:
                g.stroke(op.path, with: g.shading(op.paint, ctm: op.ctm),
                         style: StrokeStyle(lineWidth: op.lineWidth, lineCap: op.cap, lineJoin: op.join))
            case .text:
                guard let t = op.text else { continue }
                let color: Color
                if case .css(let c) = op.paint.kind { color = BearColor.color(c) } else { color = .white }
                let label = Text(t).font(.system(size: max(1, op.textSize), weight: op.textWeight, design: .monospaced)).foregroundColor(color)
                g.draw(label, at: op.textAt, anchor: op.textBaseline ? (op.textCenter ? .bottom : .bottomLeading) : (op.textCenter ? .center : .bottomLeading))
            }
        }
    }
}
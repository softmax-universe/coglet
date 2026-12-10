import Foundation

// MARK: - CALayer surface (AppKit)

#if canImport(AppKit) && canImport(QuartzCore)
import AppKit
import QuartzCore

extension OverlaySketchRuntime {
    /// Runtime backed by a native `OverlaySketchLayerSurface` (add `rootLayer` under the canvas layer).
    public static func layerBacked(
        canvasSize: CGSize,
        isHostFlipped: Bool = true,
        reduceMotion: @escaping @MainActor () -> Bool = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
    ) -> OverlaySketchRuntime {
        OverlaySketchRuntime(surface: OverlaySketchLayerSurface(
            canvasSize: canvasSize,
            isHostFlipped: isHostFlipped,
            reduceMotion: reduceMotion
        ))
    }

    public var layerSurface: OverlaySketchLayerSurface? { surface as? OverlaySketchLayerSurface }
    public var rootLayer: CALayer? { layerSurface?.rootLayer }
}

/// Core Animation renderer: one container `CALayer` per mark, named with the mark id.
/// Strokes reveal by animating `strokeEnd`, tapered strokes through a stroke mask, fills/text by opacity.
/// Under Reduce Motion reveals are instant and tones use the high-contrast palette.
@MainActor
public final class OverlaySketchLayerSurface: OverlaySketchSurface {
    public let rootLayer: CALayer = {
        let layer = CALayer()
        layer.masksToBounds = false
        return layer
    }()

    public private(set) var geometry: OverlaySketchGeometry

    private struct Entry {
        let mark: OverlaySketchMark
        let reduceMotion: Bool
        let layer: CALayer
        let drawSeconds: TimeInterval
    }

    private var entries: [String: Entry] = [:]
    /// Layers playing their erase animation; removed lazily once `departingDeadline` has passed.
    private var departing: [CALayer] = []
    private var departingDeadline: CFTimeInterval = 0
    private let reduceMotionProvider: @MainActor () -> Bool
    private let contentsScale: CGFloat

    public init(
        canvasSize: CGSize,
        isHostFlipped: Bool = true,
        reduceMotion: @escaping @MainActor () -> Bool = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
    ) {
        self.geometry = OverlaySketchGeometry(size: canvasSize, isHostFlipped: isHostFlipped)
        self.reduceMotionProvider = reduceMotion
        self.contentsScale = NSScreen.main?.backingScaleFactor ?? 2
        rootLayer.frame = CGRect(origin: .zero, size: canvasSize)
    }

    /// Resizes the canvas; layers rebuild on the next `sync` (call `OverlaySketchRuntime.refresh()`).
    public func resize(to canvasSize: CGSize) {
        geometry.size = canvasSize
        rootLayer.frame = CGRect(origin: .zero, size: canvasSize)
        removeAll()
    }

    // MARK: OverlaySketchSurface

    public func sync(marks: [OverlaySketchMark], revealedPartIDs: Set<String>) {
        purgeDeparted()
        let reduceMotion = reduceMotionProvider()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let live = Set(marks.map(\.id))
        for (id, entry) in entries where !live.contains(id) {
            entry.layer.removeFromSuperlayer()
            entries[id] = nil
        }
        for (index, mark) in marks.enumerated() {
            let visible = revealedPartIDs.contains(mark.partID)
            let entry: Entry
            if let existing = entries[mark.id], existing.mark == mark, existing.reduceMotion == reduceMotion {
                entry = existing
            } else {
                entries[mark.id]?.layer.removeFromSuperlayer()
                let built = build(mark, reduceMotion: reduceMotion)
                rootLayer.addSublayer(built.layer)
                entry = Entry(mark: mark, reduceMotion: reduceMotion, layer: built.layer, drawSeconds: built.seconds)
                entries[mark.id] = entry
            }
            entry.layer.zPosition = CGFloat(index)
            if entry.layer.isHidden == visible {
                entry.layer.removeAllAnimations()
                entry.layer.sublayers?.forEach { $0.removeAllAnimations() }
                entry.layer.mask?.removeAllAnimations()
            }
            entry.layer.isHidden = !visible
        }
        CATransaction.commit()
    }

    public func reveal(markIDs: [String], animated: Bool) -> TimeInterval {
        var offset: TimeInterval = 0
        let reduceMotion = reduceMotionProvider()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for id in markIDs {
            guard let entry = entries[id] else { continue }
            entry.layer.isHidden = false
            guard animated, !reduceMotion, !entry.reduceMotion else { continue }
            animateReveal(entry, delay: offset)
            offset += entry.drawSeconds
        }
        CATransaction.commit()
        return offset
    }

    public func erase(markIDs: [String], animated: Bool) -> TimeInterval {
        purgeDeparted(force: false)
        let reduceMotion = reduceMotionProvider()
        var offset: TimeInterval = 0
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for id in markIDs.reversed() {
            guard let entry = entries.removeValue(forKey: id) else { continue }
            guard animated, !reduceMotion, !entry.reduceMotion, !entry.layer.isHidden else {
                entry.layer.removeFromSuperlayer()
                continue
            }
            animateErase(entry, delay: offset)
            offset += entry.drawSeconds
            departing.append(entry.layer)
        }
        CATransaction.commit()
        if !departing.isEmpty { departingDeadline = max(departingDeadline, CACurrentMediaTime() + offset + 0.1) }
        return offset
    }

    public func removeAll() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for entry in entries.values { entry.layer.removeFromSuperlayer() }
        entries = [:]
        purgeDeparted(force: true)
        CATransaction.commit()
    }

    /// Erased layers finish invisible (model values are already at the erased state); drop them from
    /// the tree once their animations are over, or immediately when `force`.
    private func purgeDeparted(force: Bool = false) {
        guard !departing.isEmpty, force || CACurrentMediaTime() >= departingDeadline else { return }
        for layer in departing { layer.removeFromSuperlayer() }
        departing = []
    }

    /// Names of mark layers still playing an erase animation (tests).
    public var departingLayerCount: Int { departing.count }

    // MARK: Introspection (tests)

    public var markLayerIDs: [String] { entries.keys.sorted() }

    public func markLayer(for markID: String) -> CALayer? { entries[markID]?.layer }

    // MARK: Animation

    private func animateReveal(_ entry: Entry, delay: TimeInterval) {
        let layer = entry.layer
        let duration = entry.drawSeconds
        func add(to target: CALayer, keyPath: String) {
            let animation = CABasicAnimation(keyPath: keyPath)
            animation.fromValue = 0.0
            animation.toValue = 1.0
            animation.duration = duration
            animation.beginTime = target.convertTime(CACurrentMediaTime(), from: nil) + delay
            animation.fillMode = .backwards
            animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            target.add(animation, forKey: "sketch.reveal")
        }
        if let mask = layer.mask {
            add(to: mask, keyPath: "strokeEnd")
        }
        for sub in layer.sublayers ?? [] {
            if sub.name == "stroke" {
                add(to: sub, keyPath: "strokeEnd")
            } else {
                add(to: sub, keyPath: "opacity")
            }
        }
    }

    /// Mirror of `animateReveal`: the model value jumps to the erased state, the animation plays
    /// 1 -> 0 (`.both` keeps the start value visible through the delay behind earlier erases).
    private func animateErase(_ entry: Entry, delay: TimeInterval) {
        let duration = entry.drawSeconds
        func add(to target: CALayer, keyPath: String) {
            let animation = CABasicAnimation(keyPath: keyPath)
            animation.fromValue = 1.0
            animation.toValue = 0.0
            animation.duration = duration
            animation.beginTime = target.convertTime(CACurrentMediaTime(), from: nil) + delay
            animation.fillMode = .both
            animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            target.add(animation, forKey: "sketch.erase")
        }
        if let mask = entry.layer.mask as? CAShapeLayer {
            mask.strokeEnd = 0
            add(to: mask, keyPath: "strokeEnd")
        }
        for sub in entry.layer.sublayers ?? [] {
            if sub.name == "stroke", let shape = sub as? CAShapeLayer {
                shape.strokeEnd = 0
                add(to: shape, keyPath: "strokeEnd")
            } else {
                sub.opacity = 0
                add(to: sub, keyPath: "opacity")
            }
        }
    }

    // MARK: Layer construction

    private func tint(_ tone: OverlayToneToken, reduceMotion: Bool, alpha: CGFloat = 1) -> CGColor {
        let base = (reduceMotion ? tone.highContrastColor : tone.color).cgColor
        return alpha >= 1 ? base : (base.copy(alpha: base.alpha * alpha) ?? base)
    }

    private func lineWidth(milli: Int, minimum: CGFloat = 1) -> CGFloat {
        max(minimum, CGFloat(milli) * geometry.unit)
    }

    private func shape(
        _ name: String,
        path: CGPath,
        stroke: CGColor? = nil,
        fill: CGColor? = nil,
        lineWidth: CGFloat = 0
    ) -> CAShapeLayer {
        let layer = CAShapeLayer()
        layer.name = name
        layer.frame = rootLayer.bounds
        layer.path = path
        layer.strokeColor = stroke
        layer.fillColor = fill
        layer.lineWidth = lineWidth
        layer.lineCap = .round
        layer.lineJoin = .round
        return layer
    }

    private func textLayer(
        _ string: String,
        fontPoints: CGFloat,
        color: CGColor,
        topLeft: CGPoint,
        maxWidth: CGFloat,
        centered: Bool = false
    ) -> CATextLayer {
        let font = NSFont.systemFont(ofSize: fontPoints, weight: .medium)
        let measured = NSString(string: string).size(withAttributes: [.font: font])
        let width = min(maxWidth, ceil(measured.width) + 2)
        let height = ceil(measured.height) + 2
        let origin = CGPoint(x: centered ? topLeft.x - width / 2 : topLeft.x, y: topLeft.y)
        let layer = CATextLayer()
        layer.name = "text"
        layer.string = string
        layer.font = font
        layer.fontSize = fontPoints
        layer.foregroundColor = color
        layer.alignmentMode = centered ? .center : .left
        layer.truncationMode = .end
        layer.isWrapped = false
        layer.contentsScale = contentsScale
        layer.frame = geometry.frame(topLeft: origin, size: CGSize(width: width, height: height))
        return layer
    }

    private func polylinePath(_ points: [CGPoint], close: Bool = false) -> CGMutablePath {
        let path = CGMutablePath()
        guard let first = points.first else { return path }
        path.move(to: first)
        for p in points.dropFirst() { path.addLine(to: p) }
        if close { path.closeSubpath() }
        return path
    }

    private func build(_ mark: OverlaySketchMark, reduceMotion: Bool) -> (layer: CALayer, seconds: TimeInterval) {
        let container = CALayer()
        container.name = mark.id
        container.frame = rootLayer.bounds
        container.isHidden = true
        let color = tint(mark.tone, reduceMotion: reduceMotion)
        let unit = geometry.unit

        func fillColor(_ fill: OverlaySketchFill) -> CGColor? {
            switch fill {
            case .none: return nil
            case .tint: return tint(mark.tone, reduceMotion: reduceMotion, alpha: 0.2)
            case .solid: return color
            }
        }

        switch mark.content {
        case .stroke(let pts, let width, let taper, let smooth):
            let layerPoints = pts.map { geometry.point($0) }
            if taper == .none {
                let sampled = smooth ? OverlaySketchOutline.resample(layerPoints, smooth: true, perSegment: 8) : layerPoints
                container.addSublayer(shape("stroke", path: polylinePath(sampled), stroke: color, lineWidth: lineWidth(milli: width)))
            } else {
                let centerline = OverlaySketchOutline.resample(layerPoints, smooth: smooth, perSegment: 8)
                let half = lineWidth(milli: width) / 2
                let outline = OverlaySketchOutline.taperedPolygon(centerline: centerline, halfWidth: half, taper: taper)
                container.addSublayer(shape("body", path: polylinePath(outline, close: true), fill: color))
                // Reveal along the centerline through a thick stroked mask.
                let mask = shape("mask", path: polylinePath(centerline), stroke: NSColor.black.cgColor, lineWidth: half * 2 + 4)
                container.mask = mask
            }

        case .line(let pts, let width):
            let a = geometry.point(pts[0])
            let b = geometry.point(pts[1])
            container.addSublayer(shape("stroke", path: polylinePath([a, b]), stroke: color, lineWidth: lineWidth(milli: width)))

        case .arrow(let pts, let width):
            let a = geometry.point(pts[0])
            let b = geometry.point(pts[1])
            let w = lineWidth(milli: width)
            let path = polylinePath([a, b])
            let angle = atan2(b.y - a.y, b.x - a.x)
            let head = max(12, w * 5)
            let spread = CGFloat.pi / 7
            for sign in [CGFloat(-1), CGFloat(1)] {
                path.move(to: b)
                path.addLine(to: CGPoint(
                    x: b.x - head * cos(angle + sign * spread),
                    y: b.y - head * sin(angle + sign * spread)
                ))
            }
            container.addSublayer(shape("stroke", path: path, stroke: color, lineWidth: w))

        case .polygon(let pts, let width, let fill):
            let path = polylinePath(pts.map { geometry.point($0) }, close: true)
            if let f = fillColor(fill) { container.addSublayer(shape("fill", path: path, fill: f)) }
            if width > 0 { container.addSublayer(shape("stroke", path: path, stroke: color, lineWidth: lineWidth(milli: width))) }

        case .rect(let box, let width, let fill), .ellipse(let box, let width, let fill):
            let rect = geometry.rect(box)
            let path = CGMutablePath()
            if case .ellipse = mark.content {
                path.addEllipse(in: rect)
            } else {
                path.addRect(rect)
            }
            if let f = fillColor(fill) { container.addSublayer(shape("fill", path: path, fill: f)) }
            if width > 0 { container.addSublayer(shape("stroke", path: path, stroke: color, lineWidth: lineWidth(milli: width))) }

        case .wash(let washShape, let box, let alpha):
            let rect = geometry.rect(box)
            let path = CGMutablePath()
            switch washShape {
            case .ellipse:
                path.addEllipse(in: rect)
            case .rect:
                let radius = min(rect.width, rect.height) * 0.12
                path.addRoundedRect(in: rect, cornerWidth: radius, cornerHeight: radius)
            }
            container.addSublayer(shape("fill", path: path, fill: tint(mark.tone, reduceMotion: reduceMotion, alpha: CGFloat(alpha) / 100)))

        case .text(let at, let text, let size):
            let topLeft = geometry.topLeft(xMilli: Double(at.x), yMilli: Double(at.y))
            let maxWidth = max(1, geometry.size.width - topLeft.x)
            container.addSublayer(textLayer(text, fontPoints: max(6, CGFloat(size) * unit), color: color, topLeft: topLeft, maxWidth: maxWidth))

        case .graph(let box, let style, let pts, let title):
            buildGraph(into: container, mark: mark, box: box, style: style, data: pts, title: title, reduceMotion: reduceMotion)

        case .timeline(let box, let events):
            buildTimeline(into: container, mark: mark, box: box, events: events, reduceMotion: reduceMotion)
        }

        return (container, geometry.revealDuration(of: mark))
    }

    private func buildGraph(
        into container: CALayer,
        mark: OverlaySketchMark,
        box: OverlaySketchBox,
        style: OverlaySketchGraphStyle,
        data: [OverlaySketchPoint],
        title: String?,
        reduceMotion: Bool
    ) {
        let color = tint(mark.tone, reduceMotion: reduceMotion)
        let axisColor = tint(.grey, reduceMotion: reduceMotion)
        let left = Double(box.x) + Double(box.w) * 0.10
        let right = Double(box.x + box.w) - Double(box.w) * 0.04
        let top = Double(box.y) + Double(box.h) * (title == nil ? 0.06 : 0.18)
        let bottom = Double(box.y + box.h) - Double(box.h) * 0.12

        var minX = Double(data.map(\.x).min() ?? 0)
        var maxX = Double(data.map(\.x).max() ?? 1)
        var minY = Double(data.map(\.y).min() ?? 0)
        var maxY = Double(data.map(\.y).max() ?? 1)
        if style == .bar { minY = min(minY, 0); maxY = max(maxY, 0) }
        if maxX <= minX { minX -= 1; maxX += 1 }
        if maxY <= minY { minY -= 1; maxY += 1 }
        func mapped(_ p: OverlaySketchPoint) -> CGPoint {
            let fx = (Double(p.x) - minX) / (maxX - minX)
            let fy = (Double(p.y) - minY) / (maxY - minY)
            return geometry.point(xMilli: left + fx * (right - left), yMilli: bottom - fy * (bottom - top))
        }

        let axes = polylinePath([
            geometry.point(xMilli: left, yMilli: top),
            geometry.point(xMilli: left, yMilli: bottom),
            geometry.point(xMilli: right, yMilli: bottom)
        ])
        container.addSublayer(shape("stroke", path: axes, stroke: axisColor, lineWidth: lineWidth(milli: 14)))

        switch style {
        case .line:
            container.addSublayer(shape("stroke", path: polylinePath(data.map(mapped)), stroke: color, lineWidth: lineWidth(milli: 30)))
        case .scatter:
            let path = CGMutablePath()
            let radius = max(2, 38 * geometry.unit)
            for p in data.map(mapped) {
                path.addEllipse(in: CGRect(x: p.x - radius, y: p.y - radius, width: radius * 2, height: radius * 2))
            }
            container.addSublayer(shape("fill", path: path, fill: color))
        case .bar:
            let path = CGMutablePath()
            let baseline = mapped(OverlaySketchPoint(0, 0)).y
            let barWidth = max(2, CGFloat((right - left) / Double(data.count)) * geometry.size.width / CGFloat(OverlaySketchLimits.canvas) * 0.6)
            for p in data.map(mapped) {
                let y0 = min(p.y, baseline)
                path.addRect(CGRect(x: p.x - barWidth / 2, y: y0, width: barWidth, height: abs(baseline - p.y)))
            }
            container.addSublayer(shape("fill", path: path, fill: color.copy(alpha: 0.85) ?? color))
        }

        if let title {
            let topLeft = geometry.topLeft(xMilli: Double(box.x), yMilli: Double(box.y))
            container.addSublayer(textLayer(
                title,
                fontPoints: max(6, 190 * geometry.unit),
                color: tint(.ink, reduceMotion: reduceMotion),
                topLeft: topLeft,
                maxWidth: max(1, CGFloat(box.w) * geometry.size.width / CGFloat(OverlaySketchLimits.canvas))
            ))
        }
    }

    private func buildTimeline(
        into container: CALayer,
        mark: OverlaySketchMark,
        box: OverlaySketchBox,
        events: [OverlaySketchTimelineEvent],
        reduceMotion: Bool
    ) {
        let color = tint(mark.tone, reduceMotion: reduceMotion)
        let ink = tint(.ink, reduceMotion: reduceMotion)
        let cy = Double(box.y) + Double(box.h) / 2
        let tick = Double(box.h) * 0.16
        let path = polylinePath([
            geometry.point(xMilli: Double(box.x), yMilli: cy),
            geometry.point(xMilli: Double(box.x + box.w), yMilli: cy)
        ])
        for event in events {
            let x = Double(box.x) + Double(event.t) / Double(OverlaySketchLimits.canvas) * Double(box.w)
            path.move(to: geometry.point(xMilli: x, yMilli: cy - tick))
            path.addLine(to: geometry.point(xMilli: x, yMilli: cy + tick))
        }
        container.addSublayer(shape("stroke", path: path, stroke: color, lineWidth: lineWidth(milli: 30)))

        let fontMilli = min(180.0, Double(box.h) * 0.24)
        let fontPoints = max(6, CGFloat(fontMilli) * geometry.unit)
        for (index, event) in events.enumerated() {
            let x = Double(box.x) + Double(event.t) / Double(OverlaySketchLimits.canvas) * Double(box.w)
            let above = index % 2 == 0
            let anchorY = above ? cy - tick - fontMilli * 1.3 : cy + tick
            let topLeft = geometry.topLeft(xMilli: x, yMilli: anchorY)
            container.addSublayer(textLayer(event.label, fontPoints: fontPoints, color: ink, topLeft: topLeft, maxWidth: geometry.size.width, centered: true))
        }
    }
}
#endif

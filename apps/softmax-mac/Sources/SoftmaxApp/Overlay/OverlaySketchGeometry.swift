import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif

// MARK: - Pure geometry (canvas milli -> layer points, outlines)

public struct OverlaySketchGeometry: Equatable, Sendable {
    public var size: CGSize
    /// True when the hosting layer has a top-left origin (flipped `OverlayCanvasView`).
    public var isHostFlipped: Bool

    public init(size: CGSize, isHostFlipped: Bool = true) {
        self.size = size
        self.isHostFlipped = isHostFlipped
    }

    /// Points per canvas milli on the shorter side (widths and text sizes use this).
    public var unit: CGFloat { min(size.width, size.height) / CGFloat(OverlaySketchLimits.canvas) }

    /// Top-left-origin point for a milli coordinate.
    public func topLeft(xMilli: Double, yMilli: Double) -> CGPoint {
        CGPoint(
            x: CGFloat(xMilli) / CGFloat(OverlaySketchLimits.canvas) * size.width,
            y: CGFloat(yMilli) / CGFloat(OverlaySketchLimits.canvas) * size.height
        )
    }

    /// Layer-space point for a milli coordinate.
    public func point(xMilli: Double, yMilli: Double) -> CGPoint {
        let p = topLeft(xMilli: xMilli, yMilli: yMilli)
        return isHostFlipped ? p : CGPoint(x: p.x, y: size.height - p.y)
    }

    public func point(_ p: OverlaySketchPoint) -> CGPoint {
        point(xMilli: Double(p.x), yMilli: Double(p.y))
    }

    public func rect(_ box: OverlaySketchBox) -> CGRect {
        let a = topLeft(xMilli: Double(box.x), yMilli: Double(box.y))
        let b = topLeft(xMilli: Double(box.x + box.w), yMilli: Double(box.y + box.h))
        let width = b.x - a.x
        let height = b.y - a.y
        return isHostFlipped
            ? CGRect(x: a.x, y: a.y, width: width, height: height)
            : CGRect(x: a.x, y: size.height - b.y, width: width, height: height)
    }

    /// Layer-space frame for an item whose top-left corner sits at `topLeft` (top-left-origin points).
    public func frame(topLeft: CGPoint, size itemSize: CGSize) -> CGRect {
        isHostFlipped
            ? CGRect(x: topLeft.x, y: topLeft.y, width: itemSize.width, height: itemSize.height)
            : CGRect(x: topLeft.x, y: size.height - topLeft.y - itemSize.height, width: itemSize.width, height: itemSize.height)
    }

    /// Reveal time in seconds for a mark (stroke-length based; bounded).
    public func revealDuration(of mark: OverlaySketchMark) -> TimeInterval {
        switch mark.content {
        case .stroke(let pts, _, _, _), .line(let pts, _), .arrow(let pts, _), .polygon(let pts, _, _):
            let length = OverlaySketchOutline.length(of: pts.map { topLeft(xMilli: Double($0.x), yMilli: Double($0.y)) })
            return min(0.9, max(0.18, Double(length) / 900.0))
        case .rect, .ellipse: return 0.35
        case .wash: return 0.4
        case .text: return 0.3
        case .graph: return 0.8
        case .timeline: return 0.7
        }
    }
}

enum OverlaySketchOutline {
    static func length(of points: [CGPoint]) -> CGFloat {
        guard points.count > 1 else { return 0 }
        var total: CGFloat = 0
        for index in 1..<points.count {
            total += hypot(points[index].x - points[index - 1].x, points[index].y - points[index - 1].y)
        }
        return total
    }

    /// Samples a polyline (linear) or Catmull-Rom spline through `points`, `perSegment` samples per span.
    static func resample(_ points: [CGPoint], smooth: Bool, perSegment: Int) -> [CGPoint] {
        guard points.count >= 2, perSegment >= 1 else { return points }
        var out: [CGPoint] = []
        for i in 0..<(points.count - 1) {
            let p1 = points[i]
            let p2 = points[i + 1]
            let p0 = points[max(i - 1, 0)]
            let p3 = points[min(i + 2, points.count - 1)]
            for step in 0..<perSegment {
                let t = CGFloat(step) / CGFloat(perSegment)
                if smooth {
                    let t2 = t * t
                    let t3 = t2 * t
                    let x = 0.5 * ((2 * p1.x) + (-p0.x + p2.x) * t
                        + (2 * p0.x - 5 * p1.x + 4 * p2.x - p3.x) * t2
                        + (-p0.x + 3 * p1.x - 3 * p2.x + p3.x) * t3)
                    let y = 0.5 * ((2 * p1.y) + (-p0.y + p2.y) * t
                        + (2 * p0.y - 5 * p1.y + 4 * p2.y - p3.y) * t2
                        + (-p0.y + 3 * p1.y - 3 * p2.y + p3.y) * t3)
                    out.append(CGPoint(x: x, y: y))
                } else {
                    out.append(CGPoint(x: p1.x + (p2.x - p1.x) * t, y: p1.y + (p2.y - p1.y) * t))
                }
            }
        }
        out.append(points[points.count - 1])
        return out
    }

    /// Width profile in 0...1 along normalized arc position `t`.
    static func taperFactor(_ t: CGFloat, taper: OverlaySketchTaper) -> CGFloat {
        let ramp: CGFloat = 0.3
        let head = min(1, t / ramp)
        let tail = min(1, (1 - t) / ramp)
        switch taper {
        case .none: return 1
        case .start: return head
        case .end: return tail
        case .both: return min(head, tail)
        }
    }

    /// Closed outline polygon of a variable-width stroke around `centerline`.
    static func taperedPolygon(centerline: [CGPoint], halfWidth: CGFloat, taper: OverlaySketchTaper) -> [CGPoint] {
        guard centerline.count >= 2 else { return [] }
        var cumulative: [CGFloat] = [0]
        for i in 1..<centerline.count {
            cumulative.append(cumulative[i - 1] + hypot(centerline[i].x - centerline[i - 1].x, centerline[i].y - centerline[i - 1].y))
        }
        let total = cumulative[cumulative.count - 1]
        guard total > 0.0001 else {
            // Degenerate stroke: a small diamond dot.
            let c = centerline[0]
            return [
                CGPoint(x: c.x, y: c.y - halfWidth), CGPoint(x: c.x + halfWidth, y: c.y),
                CGPoint(x: c.x, y: c.y + halfWidth), CGPoint(x: c.x - halfWidth, y: c.y)
            ]
        }
        var left: [CGPoint] = []
        var right: [CGPoint] = []
        for i in 0..<centerline.count {
            let before = centerline[max(i - 1, 0)]
            let after = centerline[min(i + 1, centerline.count - 1)]
            var dx = after.x - before.x
            var dy = after.y - before.y
            let norm = hypot(dx, dy)
            if norm > 0.0001 { dx /= norm; dy /= norm } else { dx = 1; dy = 0 }
            let half = halfWidth * taperFactor(cumulative[i] / total, taper: taper)
            let nx = -dy * half
            let ny = dx * half
            left.append(CGPoint(x: centerline[i].x + nx, y: centerline[i].y + ny))
            right.append(CGPoint(x: centerline[i].x - nx, y: centerline[i].y - ny))
        }
        return left + right.reversed()
    }
}


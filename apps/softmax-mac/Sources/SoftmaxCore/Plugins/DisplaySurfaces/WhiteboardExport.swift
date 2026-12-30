import Foundation
#if canImport(CoreText)
import CoreText
#endif

public enum WhiteboardExport {
    public struct TextLine {
        public let text: String
        public let width: Double
        public let ascent: Double
        public let height: Double
    }
    /// Measure the actual fallback glyph runs, not Character counts. Canvas and SVG
    /// consume these exact lines and metrics without a second wrapping pass.
    public static func textLayout(_ text: String) -> [TextLine] {
        func measure(_ text: String) -> TextLine {
#if canImport(CoreText)
            let font = CTFontCreateWithName("Menlo" as CFString, 16, nil)
            let attributed = NSAttributedString(string: text, attributes: [
                NSAttributedString.Key(kCTFontAttributeName as String): font])
            let line = CTLineCreateWithAttributedString(attributed)
            var ascent: CGFloat = 0, descent: CGFloat = 0, leading: CGFloat = 0
            let advance = CTLineGetTypographicBounds(line, &ascent, &descent, &leading)
            let ink = CTLineGetBoundsWithOptions(line, .useGlyphPathBounds)
            let width = max(advance, ink.isNull ? 0 : ink.maxX) + max(0, ink.isNull ? 0 : -ink.minX)
            return TextLine(text: text, width: ceil(width), ascent: ceil(ascent),
                            height: max(22, ceil(ascent + descent + leading)))
#else
            // Non-Apple model tests only; native qualification uses CoreText above.
            let width = text.reduce(0.0) { $0 + ($1.unicodeScalars.allSatisfy(\.isASCII) ? 10 : 20) }
            return TextLine(text: text, width: width, ascent: 16, height: 22)
#endif
        }
        return text.components(separatedBy: .newlines).flatMap { paragraph -> [TextLine] in
            var result: [TextLine] = [], current = ""
            for character in paragraph {
                let candidate = current + String(character)
                if !current.isEmpty && measure(candidate).width > 256 {
                    result.append(measure(current)); current = String(character)
                } else { current = candidate }
            }
            result.append(measure(current))
            return result
        }
    }
    public static func lines(_ text: String) -> [String] { textLayout(text).map(\.text) }
    /// The shape as supplied. Text never resizes it, so diagram connections stay attached.
    /// Labels, sticky notes and math have one anchor point, so their shape is the text block.
    public static func shape(_ e: DisplayWhiteboard.Element) -> CGRect {
        switch e.kind {
        case .label, .sticky, .math: return textBounds(e)
        default:
            let xs = e.points.map(\.x), ys = e.points.map(\.y)
            let x = xs.min() ?? 0, y = ys.min() ?? 0
            return CGRect(x: x, y: y, width: max(1, (xs.max() ?? x) - x), height: max(1, (ys.max() ?? y) - y))
        }
    }
    /// Identical text wrapping and placement for native rendering and SVG export.
    public static func textBounds(_ e: DisplayWhiteboard.Element) -> CGRect {
        let x = e.points.map(\.x).min() ?? 0, y = e.points.map(\.y).min() ?? 0
        let layout = textLayout(e.text)
        return CGRect(x: x, y: y, width: max(280, (layout.map(\.width).max() ?? 0) + 24),
                      height: layout.reduce(24) { $0 + $1.height })
    }
    /// Everything an element paints, for highlights and export extents. Not the shape to draw.
    public static func bounds(_ e: DisplayWhiteboard.Element) -> CGRect {
        e.text.isEmpty ? shape(e) : shape(e).union(textBounds(e))
    }
    public static func bounds(_ board: DisplayWhiteboard) -> CGRect {
        let rect = board.elements.filter { $0.step <= board.step }.map(bounds).reduce(CGRect.null) { $0.union($1) }
        return rect.isNull ? CGRect(x: 0, y: 0, width: 640, height: 480) : rect.insetBy(dx: -24, dy: -24)
    }
    public static func arrowHead(_ points: [DisplayWhiteboard.Point]) -> [DisplayWhiteboard.Point] {
        let a = points[0], b = points[1], angle = atan2(b.y - a.y, b.x - a.x)
        return [ .init(b.x - 12 * cos(angle - 0.5), b.y - 12 * sin(angle - 0.5)), b,
                 .init(b.x - 12 * cos(angle + 0.5), b.y - 12 * sin(angle + 0.5)) ]
    }
    public static func svg(_ board: DisplayWhiteboard) -> Data {
        let rect = bounds(board)
        func escape(_ value: String) -> String {
            value.replacingOccurrences(of: "&", with: "&amp;").replacingOccurrences(of: "<", with: "&lt;")
                .replacingOccurrences(of: ">", with: "&gt;").replacingOccurrences(of: "\"", with: "&quot;")
        }
        func polyline(_ points: [DisplayWhiteboard.Point]) -> String {
            "<polyline points=\"" + points.map { "\($0.x),\($0.y)" }.joined(separator: " ") + "\" fill=\"none\"/>"
        }
        var body = ""
        for e in board.elements where e.step <= board.step {
            let r = shape(e), painted = bounds(e), color = "#202124"
            body += "<g stroke=\"\(color)\" stroke-width=\"2\">"
            if board.highlighted.contains(e.id) {
                body += "<rect x=\"\(painted.minX - 5)\" y=\"\(painted.minY - 5)\" width=\"\(painted.width + 10)\" height=\"\(painted.height + 10)\" fill=\"#fff0a6\" stroke=\"none\"/>"
            }
            switch e.kind {
            case .stroke: body += polyline(e.points)
            case .arrow: body += polyline(e.points) + polyline(arrowHead(e.points))
            case .circle:
                body += "<ellipse cx=\"\(r.midX)\" cy=\"\(r.midY)\" rx=\"\(r.width / 2)\" ry=\"\(r.height / 2)\" fill=\"none\"/>"
            case .box, .sticky:
                body += "<rect x=\"\(r.minX)\" y=\"\(r.minY)\" width=\"\(r.width)\" height=\"\(r.height)\" fill=\"\(e.kind == .sticky ? "#fff0a6" : "white")\"/>"
            default: break
            }
            if !e.text.isEmpty {
                body += "<text fill=\"\(color)\" stroke=\"none\" font-family=\"Menlo, monospace\" font-size=\"16\" xml:space=\"preserve\">"
                let textRect = textBounds(e)
                var top = textRect.minY + 10
                for line in textLayout(e.text) {
                    let length = line.width > 0 ? " textLength=\"\(line.width)\" lengthAdjust=\"spacingAndGlyphs\"" : ""
                    body += "<tspan x=\"\(textRect.minX + 12)\" y=\"\(top + line.ascent)\"\(length)>\(escape(line.text))</tspan>"
                    top += line.height
                }
                body += "</text>"
            }
            body += "</g>"
        }
        return Data(("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"\(rect.minX) \(rect.minY) \(rect.width) \(rect.height)\">"
            + "<rect x=\"\(rect.minX)\" y=\"\(rect.minY)\" width=\"\(rect.width)\" height=\"\(rect.height)\" fill=\"white\"/>" + body + "</svg>").utf8)
    }
}

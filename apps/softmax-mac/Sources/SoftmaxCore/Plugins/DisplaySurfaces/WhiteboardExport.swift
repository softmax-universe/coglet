import Foundation

public enum WhiteboardExport {
    public static func lines(_ text: String) -> [String] {
        text.components(separatedBy: .newlines).flatMap { line -> [String] in
            if line.isEmpty { return [""] }
            let characters = Array(line)
            return stride(from: 0, to: characters.count, by: 24).map {
                String(characters[$0..<min($0 + 28, characters.count)])
            }
        }
    }
    /// Identical text wrapping and geometry for native rendering and SVG export.
    public static func bounds(_ e: DisplayWhiteboard.Element) -> CGRect {
        let p = e.points[0]
        switch e.kind {
        case .label, .sticky, .math:
            return CGRect(x: p.x, y: p.y, width: 280, height: Double(lines(e.text).count) * 22 + 24)
        default:
            let xs = e.points.map(\.x), ys = e.points.map(\.y)
            let x = xs.min() ?? 0, y = ys.min() ?? 0
            let geometry = CGRect(x: x, y: y, width: max(1, (xs.max() ?? x) - x), height: max(1, (ys.max() ?? y) - y))
            guard !e.text.isEmpty else { return geometry }
            return geometry.union(CGRect(x: x, y: y, width: 280, height: Double(lines(e.text).count) * 22 + 24))
        }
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
            let r = bounds(e), color = "#202124"
            body += "<g stroke=\"\(color)\" stroke-width=\"2\">"
            if board.highlighted.contains(e.id) {
                body += "<rect x=\"\(r.minX - 5)\" y=\"\(r.minY - 5)\" width=\"\(r.width + 10)\" height=\"\(r.height + 10)\" fill=\"#fff0a6\" stroke=\"none\"/>"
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
                body += "<text fill=\"\(color)\" stroke=\"none\" font-family=\"monospace\" font-size=\"16\">"
                for (index, line) in lines(e.text).enumerated() {
                    body += "<tspan x=\"\(r.minX + 12)\" y=\"\(r.minY + 28 + Double(index) * 22)\">\(escape(line))</tspan>"
                }
                body += "</text>"
            }
            body += "</g>"
        }
        return Data(("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"\(rect.minX) \(rect.minY) \(rect.width) \(rect.height)\">"
            + "<rect x=\"\(rect.minX)\" y=\"\(rect.minY)\" width=\"\(rect.width)\" height=\"\(rect.height)\" fill=\"white\"/>" + body + "</svg>").utf8)
    }
}

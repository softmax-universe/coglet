import AppKit
import XCTest

/// What is really on screen behind a contrast finding. The audit names an
/// element but not the colours it sampled, and some findings come from how a
/// short label is rasterized or from something drawn over it, not its ink.
enum AuditPixels {
    @MainActor
    static func describe(_ element: XCUIElement) -> String {
        guard element.exists, let bitmap = NSBitmapImageRep(data: element.screenshot().pngRepresentation) else {
            return "no screenshot"
        }
        return describe(bitmap)
    }

    /// The commonest colours, and the best contrast any pixel has against the
    /// commonest one, for the whole crop and for its upper and lower halves.
    static func describe(_ bitmap: NSBitmapImageRep) -> String {
        let height = bitmap.pixelsHigh
        let parts = [("all", 0..<height), ("upper", 0..<height / 2), ("lower", height / 2..<height)]
        return "\(bitmap.pixelsWide)x\(height) " + parts.map { name, rows in
            "\(name) \(summary(bitmap, rows: rows))"
        }.joined(separator: "; ")
    }

    private static func summary(_ bitmap: NSBitmapImageRep, rows: Range<Int>) -> String {
        var counts: [Int: Int] = [:]
        for y in rows {
            for x in 0..<bitmap.pixelsWide {
                guard let color = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
                let channels = [color.redComponent, color.greenComponent, color.blueComponent]
                counts[channels.reduce(0) { $0 << 8 | Int(($1 * 255).rounded()) }, default: 0] += 1
            }
        }
        let ranked = counts.sorted { ($0.value, $0.key) > ($1.value, $1.key) }
        guard let background = ranked.first?.key else { return "empty" }
        let best = counts.keys.map { ($0, contrast($0, background)) }.max { $0.1 < $1.1 }!
        let common = ranked.prefix(4).map { String(format: "#%06X x%d", $0.key, $0.value) }.joined(separator: " ")
        return "\(common), best ink " + String(format: "#%06X %.2f:1", best.0, best.1)
    }

    /// WCAG 2 contrast ratio.
    private static func contrast(_ a: Int, _ b: Int) -> Double {
        let (first, second) = (luminance(a), luminance(b))
        return (max(first, second) + 0.05) / (min(first, second) + 0.05)
    }

    private static func luminance(_ rgb: Int) -> Double {
        let linear = [rgb >> 16 & 255, rgb >> 8 & 255, rgb & 255].map { value -> Double in
            let channel = Double(value) / 255
            return channel <= 0.04045 ? channel / 12.92 : pow((channel + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
    }
}

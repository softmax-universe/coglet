import Foundation
import simd

/// Colour schemes: ROLE -> colour, never a bear. Mirrors lib/schemes.py.
public final class BearSchemes {
    public struct Scheme: Decodable {
        public let name, label: String
        let mono: Bool?
        /// sRGB hex colors by role for palette swatches; nil preserves each model's own palette.
        public let colors: [String: String]?
    }
    struct File: Decodable { let roles: [String]; let schemes: [Scheme] }
    public let all: [Scheme]
    let roles: [String]
    public init(url: URL) throws {
        let f = try JSONDecoder().decode(File.self, from: Data(contentsOf: url))
        all = f.schemes; roles = f.roles
    }
    public subscript(_ name: String) -> Scheme? { all.first { $0.name == name } }
}

func rgb(_ h: String) -> SIMD3<Double> {
    let v = Int(h.dropFirst(), radix: 16) ?? 0
    return SIMD3(Double(v >> 16 & 255), Double(v >> 8 & 255), Double(v & 255))
}
func linear(_ c: SIMD3<Double>) -> SIMD3<Float> {
    func f(_ x: Double) -> Float { let x = x / 255; return Float(x <= 0.04045 ? x / 12.92 : pow((x + 0.055) / 1.055, 2.4)) }
    return SIMD3(f(c.x), f(c.y), f(c.z))
}
private func lum(_ c: SIMD3<Double>) -> Double { (0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z) / 255 }

struct Palette {
    var colors: [SIMD3<Float>]   // linear, in the bear file's role order
    var ri, rp: Double           // iris and pupil size, in radians on the eyeball
    var mono: Bool
    var background: SIMD3<Float>
    var backdrop: SIMD3<Double>  // the same colour in sRGB, 0...1
    var mainLum: Double

    init(_ bear: BearHeader, _ scheme: BearSchemes.Scheme?) {
        ri = bear.eye.ri; rp = bear.eye.rp; mono = scheme?.mono ?? false
        var p = bear.palette.mapValues(rgb)
        if let c = scheme?.colors {
            var q = c.mapValues(rgb)
            for k in ["ear", "arm", "foot"] where q[k] == nil { q[k] = q["main"] }
            q["white"] = q["white"] ?? SIMD3(repeating: 255); q["tongue"] = q["tongue"] ?? rgb("#e8808a")
            let u = q[bear.underEye] ?? q["main"]!, dark = lum(u) < 0.42
            func mix(_ a: SIMD3<Double>, _ b: SIMD3<Double>, _ k: Double) -> SIMD3<Double> { a * (1 - k) + b * k }
            q["lid"] = dark ? mix(u, SIMD3(repeating: 255), 0.03) : mix(u, .zero, 0.06)
            q["lash"] = dark ? mix(u, q["light"]!, 0.8) : mix(q["nose"]!, .zero, 0.3)
            if dark { ri = min(ri, 1.06); rp = min(rp, 0.74) }
            p = q
        }
        colors = bear.roles.map { linear(p[$0] ?? SIMD3(255, 0, 255)) }
        backdrop = (p["bg"] ?? SIMD3(repeating: 200)) / 255; background = linear(p["bg"] ?? SIMD3(repeating: 200)); mainLum = lum(p["main"]!)
    }
    static func prop(_ h: String, mono: Bool) -> SIMD3<Float> { let c = rgb(h); return linear(mono ? SIMD3(repeating: lum(c) * 255) : c) }
}

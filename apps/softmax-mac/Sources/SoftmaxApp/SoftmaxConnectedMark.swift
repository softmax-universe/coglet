import SwiftUI

/// The Softmax crest on a white disc, in the corner of a connected place's icon. It is drawn
/// here and takes nothing from the app or site under it.
struct SoftmaxConnectedMark: View {
    /// Share of the icon's diameter.
    static let scale: CGFloat = 0.42
    let diameter: CGFloat

    /// Paths and colors of `Design/SoftmaxMark.svg`, in its 100 x 100 view box.
    private static let bands: [(String, Color)] = [
        ("M 47 6 C 49 3, 53 3, 56 7 L 72 24 C 75 27, 74 33, 69 40 C 62 49, 51 52, 39 48 C 28 44, 18 45, 11 53 C 8 56, 6 54, 8 49 C 14 35, 31 17, 47 6 Z",
         Color(red: 0xBB / 255, green: 0xCC / 255, blue: 0xF3 / 255)),
        ("M 80 31 C 82 28, 85 31, 84 37 C 82 52, 74 67, 61 74 C 48 80, 35 76, 23 74 C 15 72, 9 75, 5 79 C 2 82, 2 76, 4 70 C 9 57, 21 51, 35 55 C 48 59, 61 57, 70 46 C 75 40, 78 35, 80 31 Z",
         Color(red: 0x85 / 255, green: 0x9E / 255, blue: 0xBE / 255)),
        ("M 89 45 C 91 42, 94 46, 95 54 C 97 65, 98 76, 97 84 C 95 92, 87 96, 75 96 L 25 96 C 11 96, 4 92, 3 85 C 2 80, 7 77, 15 78 C 27 79, 41 85, 57 82 C 73 79, 84 65, 89 45 Z",
         Color(red: 0x0F / 255, green: 0x28 / 255, blue: 0x5B / 255))
    ]

    /// Reads the absolute M, L, C and Z commands the crest uses.
    static func path(_ data: String) -> Path {
        var path = Path()
        var command: Character = "Z"
        var numbers: [CGFloat] = []
        for token in data.split(whereSeparator: { $0 == " " || $0 == "," }) {
            if let value = Double(token) {
                numbers.append(CGFloat(value))
            } else {
                command = token.first ?? "Z"
                if command == "Z" { path.closeSubpath() }
            }
            if command == "C", numbers.count == 6 {
                path.addCurve(to: CGPoint(x: numbers[4], y: numbers[5]),
                              control1: CGPoint(x: numbers[0], y: numbers[1]),
                              control2: CGPoint(x: numbers[2], y: numbers[3]))
                numbers = []
            } else if command == "M" || command == "L", numbers.count == 2 {
                let point = CGPoint(x: numbers[0], y: numbers[1])
                if command == "M" { path.move(to: point) } else { path.addLine(to: point) }
                numbers = []
            }
        }
        return path
    }

    var body: some View {
        let side = diameter * Self.scale
        let crest = side * 0.68
        ZStack {
            Circle().fill(.white)
            // The rim keeps the disc visible on a white icon over a white window.
            Circle().strokeBorder(Color.black.opacity(0.35), lineWidth: 1)
            ZStack {
                ForEach(Self.bands.indices, id: \.self) { index in
                    Self.path(Self.bands[index].0)
                        .applying(CGAffineTransform(scaleX: crest / 100, y: crest / 100))
                        .fill(Self.bands[index].1)
                }
            }
            .frame(width: crest, height: crest)
        }
        .frame(width: side, height: side)
        .accessibilityHidden(true)
    }
}

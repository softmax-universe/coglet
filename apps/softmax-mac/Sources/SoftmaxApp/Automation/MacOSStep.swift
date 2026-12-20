import CogletTypes
import CoreGraphics
import Foundation
import SoftmaxRuntime

struct MacOSStep {
    enum Input {
        case click(count: Int, Point)
        case text(String)
        case chord(key: CGKeyCode, modifiers: [Modifier], label: String)
        case scroll(Point, delta: Int)
        case drag(Point, Point)
    }

    struct Point {
        let display: UInt64
        let x: Int
        let y: Int

        func location() throws -> CGPoint {
            guard let displayID = CGDirectDisplayID(exactly: display),
                  CGDisplayIsActive(displayID) != 0 else { throw ExtensionSurfaceFailure.invalidArguments }
            let bounds = CGDisplayBounds(displayID)
            guard !bounds.isEmpty, !bounds.isInfinite else { throw ExtensionSurfaceFailure.invalidArguments }
            return CGPoint(x: bounds.minX + (bounds.width - 1) * CGFloat(x) / 10_000,
                           y: bounds.minY + (bounds.height - 1) * CGFloat(y) / 10_000)
        }

        var label: String { "display \(display), (\(x), \(y))" }
    }

    enum Modifier: String {
        case command, control, option, shift

        var code: CGKeyCode {
            switch self {
            case .command: 55
            case .control: 59
            case .option: 58
            case .shift: 56
            }
        }

        var flag: CGEventFlags {
            switch self {
            case .command: .maskCommand
            case .control: .maskControl
            case .option: .maskAlternate
            case .shift: .maskShift
            }
        }
    }

    let target: String
    let description: String
    let input: Input

    init(_ wire: CBORValue) throws {
        try validateMacOSWire(wire, rule: "macos-step-args")
        guard case .text(let target)? = wire["target_bundle_id"],
              case .text(let description)? = wire["description"],
              case .text(let kind)? = wire["kind"] else { throw ExtensionSurfaceFailure.invalidArguments }
        self.target = target
        self.description = description
        func point(x: String = "x_milli", y: String = "y_milli") throws -> Point {
            guard case .unsigned(let display)? = wire["display_id"],
                  case .unsigned(let px)? = wire[x], case .unsigned(let py)? = wire[y],
                  px <= 10_000, py <= 10_000 else { throw ExtensionSurfaceFailure.invalidArguments }
            return Point(display: display, x: Int(px), y: Int(py))
        }
        switch kind {
        case "click", "double_click":
            input = .click(count: kind == "click" ? 1 : 2, try point())
        case "type":
            guard case .text(let text)? = wire["text"], !text.unicodeScalars.contains(where: {
                CharacterSet.controlCharacters.contains($0) || $0.properties.generalCategory == .format
            }) else { throw ExtensionSurfaceFailure.invalidArguments }
            input = .text(text)
        case "key_chord":
            guard case .text(let chord)? = wire["chord"] else { throw ExtensionSurfaceFailure.invalidArguments }
            input = try Self.chord(chord)
        case "scroll":
            let delta: Int
            switch wire["delta_milli"] {
            case .unsigned(let n): delta = Int(n)
            case .negative(let n): delta = Int(n)
            default: throw ExtensionSurfaceFailure.invalidArguments
            }
            input = .scroll(try point(), delta: delta)
        case "drag":
            input = .drag(try point(), try point(x: "to_x_milli", y: "to_y_milli"))
        default:
            throw ExtensionSurfaceFailure.invalidArguments
        }
    }

    var summary: String {
        switch input {
        case .click(let count, let point): "\(count == 1 ? "Click" : "Double-click") on \(point.label)"
        case .text(let text): "Type “\(text)”"
        case .chord(_, _, let label): "Press \(label)"
        case .scroll(let point, let delta): "Scroll \(delta) milli-units on \(point.label)"
        case .drag(let start, let end): "Drag from \(start.label) to \(end.label)"
        }
    }

    private static func chord(_ value: String) throws -> Input {
        let parts = value.lowercased().split(separator: "+", omittingEmptySubsequences: false)
        guard let key = parts.last, let code = keys[String(key)] else { throw ExtensionSurfaceFailure.invalidArguments }
        let modifiers = parts.dropLast().compactMap { part -> Modifier? in
            switch part {
            case "cmd": .command
            case "ctrl": .control
            case "alt": .option
            default: Modifier(rawValue: String(part))
            }
        }
        guard modifiers.count == parts.count - 1, Set(modifiers).count == modifiers.count else {
            throw ExtensionSurfaceFailure.invalidArguments
        }
        return .chord(key: code, modifiers: modifiers, label: (modifiers.map(\.rawValue) + [String(key)]).joined(separator: "+"))
    }

    // Quartz virtual key codes. Characters in a user's layout are entered using
    // the Unicode type step. Escape is reserved for the hardware interlock.
    private static let keys: [String: CGKeyCode] = [
        "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11,
        "q": 12, "w": 13, "e": 14, "r": 15, "y": 16, "t": 17, "1": 18, "2": 19, "3": 20,
        "4": 21, "6": 22, "5": 23, "9": 25, "7": 26, "8": 28, "0": 29, "o": 31, "u": 32,
        "i": 34, "p": 35, "return": 36, "enter": 36, "l": 37, "j": 38, "k": 40, "n": 45, "m": 46,
        "tab": 48, "space": 49, "delete": 51, "home": 115, "pageup": 116, "forwarddelete": 117,
        "end": 119, "pagedown": 121, "left": 123, "right": 124, "down": 125, "up": 126
    ]
}

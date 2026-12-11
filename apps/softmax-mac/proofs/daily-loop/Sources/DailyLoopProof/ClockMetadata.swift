import Foundation
import CoreFoundation

/// This metadata is a flat JSON object. Scan original tokens before Foundation
/// decoding so duplicate names cannot be collapsed into a plausible sample.
func decodeClockMetadata(_ data: Data) throws -> [String: Any] {
    guard let text = String(data: data, encoding: .utf8) else { throw ClockCommandError() }
    let scanner = Scanner(string: text)
    scanner.charactersToBeSkipped = .whitespacesAndNewlines
    guard scanner.scanString("{") != nil else { throw ClockCommandError() }
    let token = try NSRegularExpression(pattern: #"\G\s*("(?:[^"\\\x00-\x1f]|\\(?:["\\/bfnrt]|u[0-9a-fA-F]{4}))*"|true|false|0|[1-9][0-9]*)"#)
    func readToken() throws -> (String, Any) {
        let start = scanner.currentIndex
        let range = NSRange(start..<text.endIndex, in: text)
        guard let match = token.firstMatch(in: text, range: range), match.range.location == range.location,
              let whole = Range(match.range, in: text), let valueRange = Range(match.range(at: 1), in: text) else {
            throw ClockCommandError()
        }
        scanner.currentIndex = whole.upperBound
        let raw = String(text[valueRange])
        return (raw, try JSONSerialization.jsonObject(with: Data(raw.utf8), options: .fragmentsAllowed))
    }
    var result: [String: Any] = [:]
    while true {
        let (rawKey, keyValue) = try readToken()
        guard rawKey.hasPrefix("\""), let key = keyValue as? String, result[key] == nil,
              scanner.scanString(":") != nil else { throw ClockCommandError() }
        result[key] = try readToken().1
        if scanner.scanString("}") != nil { break }
        guard scanner.scanString(",") != nil else { throw ClockCommandError() }
    }
    guard scanner.isAtEnd else { throw ClockCommandError() }
    let fields: Set<String> = ["version", "ok", "challenge", "daemon_instance", "runtime_id", "instance", "anchor", "logical_us", "continuous_us"]
    func integer(_ key: String) -> UInt64? {
        guard let n = result[key] as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(),
              !CFNumberIsFloatType(n as CFNumber), n.doubleValue >= 0,
              let value = UInt64(n.stringValue) else { return nil }
        return value
    }
    func hex64(_ key: String) -> Bool {
        guard let value = result[key] as? String else { return false }
        return value.utf8.count == 64 && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
    guard Set(result.keys) == fields, integer("version") == 2,
          let ok = result["ok"] as? NSNumber, CFGetTypeID(ok) == CFBooleanGetTypeID(), ok.boolValue,
          ["challenge", "daemon_instance", "instance", "anchor"].allSatisfy(hex64),
          let target = result["runtime_id"] as? String, target.hasPrefix("coglet:"),
          integer("logical_us") != nil, integer("continuous_us") != nil else { throw ClockCommandError() }
    return result
}

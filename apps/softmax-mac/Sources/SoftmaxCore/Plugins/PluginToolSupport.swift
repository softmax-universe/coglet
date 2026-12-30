import Foundation

/// Strict, dependency-free validation of a tool call's JSON arguments.
public enum AgentToolArguments {
    public static let maxURLBytes = 8192
    public static let maxTitleBytes = 200
    public static let maxNameBytes = 200
    public static let maxIDBytes = 64

    public enum Failure: Error, Equatable { case invalid }

    /// Rejects unknown keys, missing required keys, non-strings and over-long values.
    /// Returns the validated string values.
    static func strings(_ args: [String: Any], required: [String: Int], optional: [String: Int] = [:]) throws -> [String: String] {
        let allowed = Set(required.keys).union(optional.keys)
        guard Set(args.keys).isSubset(of: allowed) else { throw Failure.invalid }
        var out: [String: String] = [:]
        for (key, limit) in required.merging(optional, uniquingKeysWith: { first, _ in first }) {
            guard let raw = args[key] else {
                if required[key] != nil { throw Failure.invalid }
                continue
            }
            guard let value = raw as? String, !(raw is NSNumber), value.utf8.count <= limit else { throw Failure.invalid }
            out[key] = value
        }
        for key in required.keys where (out[key] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { throw Failure.invalid }
        return out
    }

    /// Only absent or empty titles use the caller's fallback; whitespace is preserved.
    static func optionalTitle(_ raw: Any?, fallback: String) throws -> String {
        guard let raw else { return fallback }
        guard let text = raw as? String, text.utf8.count <= maxTitleBytes else { throw Failure.invalid }
        return text.isEmpty ? fallback : text
    }

    /// JSON numbers only: `true` and `"5"` are not integers.
    static func integer(_ raw: Any, in range: ClosedRange<Int>) throws -> Int {
        guard !(raw is String), let number = raw as? NSNumber, String(cString: number.objCType) != "c",
              (Double(range.lowerBound)...Double(range.upperBound)).contains(number.doubleValue),
              number.doubleValue == number.doubleValue.rounded() else { throw Failure.invalid }
        return number.intValue
    }

    /// JSON `true` or `false` only: `1` and `"true"` are not booleans.
    static func boolean(_ raw: Any) throws -> Bool {
        guard !(raw is String), let number = raw as? NSNumber, String(cString: number.objCType) == "c" else { throw Failure.invalid }
        return number.boolValue
    }

    public static func empty(_ args: [String: Any]) throws { guard args.isEmpty else { throw Failure.invalid } }

    public static func name(_ args: [String: Any], key: String) throws -> String {
        guard let value = try strings(args, required: [key: maxNameBytes])[key] else { throw Failure.invalid }
        return value.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// Words that someone other than the person wrote: short, and on one line.
enum UntrustedText {
    static func line(_ text: String) -> String {
        let line = String(String.UnicodeScalarView(text.unicodeScalars.map {
            CharacterSet.controlCharacters.contains($0) || CharacterSet.newlines.contains($0) ? " " : $0
        }))
        // One character can hold any number of combining marks, so count both.
        let short = line.trimmingCharacters(in: .whitespaces).prefix(200)
        return String(String.UnicodeScalarView(short.unicodeScalars.prefix(400)))
    }
}

/// This Mac's own time, as the planner is told it. No offset, so the model cannot shift it.
struct LocalTime {
    static var invalid: [String: Any] { ["error": "InvalidTime", "note": "Not a time that exists here, written exactly as YYYY-MM-DDTHH:MM:SS."] }
    let timeZone: TimeZone

    func string(_ date: Date) -> String { formatter("yyyy-MM-dd'T'HH:mm:ss").string(from: date) }
    func day(_ date: Date) -> String { formatter("yyyy-MM-dd").string(from: date) }
    func date(_ raw: Any?) -> Date? {
        guard let text = raw as? String, let date = formatter("yyyy-MM-dd'T'HH:mm:ss").date(from: text),
              string(date) == text else { return nil }
        return date
    }

    /// Clocks can skip a time, in some places midnight itself. That means the same span after the skip: 00:30 becomes 01:30.
    func dateOrNext(_ raw: Any?) -> Date? {
        guard let utc = TimeZone(secondsFromGMT: 0), let written = LocalTime(timeZone: utc).date(raw) else { return nil }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = utc
        let parts = calendar.dateComponents([.year, .month, .day, .hour, .minute, .second], from: written)
        calendar.timeZone = timeZone
        return calendar.date(from: parts)
    }

    private func formatter(_ format: String) -> DateFormatter {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = timeZone
        formatter.dateFormat = format
        return formatter
    }
}

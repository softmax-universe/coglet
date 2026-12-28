import Foundation

/// Inline content is literal, bounded UTF-8, never markup or a URL to load.
public enum DisplayTextPolicy {
    public static let maxBytes = 8192
    public static let maxRows = 200 // includes the header
    public static let maxColumns = 20

    public static func validate(_ text: String) throws {
        guard !text.isEmpty, text.utf8.count <= maxBytes,
              !text.unicodeScalars.contains(where: { $0.value < 32 && $0 != "\t" && $0 != "\n" && $0 != "\r" })
        else { throw DisplaySurfaceError.invalidText }
    }

    /// TSV, no quoting or escaping. CRLF and one final newline are accepted.
    public static func tableRows(_ text: String) throws -> [[String]] {
        try validate(text)
        let normalized = text.replacingOccurrences(of: "\r\n", with: "\n")
        guard !normalized.contains("\r") else { throw DisplaySurfaceError.invalidText }
        var lines = normalized.components(separatedBy: "\n")
        if lines.last == "" { lines.removeLast() }
        guard (2...maxRows).contains(lines.count) else { throw DisplaySurfaceError.invalidText }
        let rows = lines.map { $0.components(separatedBy: "\t") }
        let width = rows[0].count
        guard (1...maxColumns).contains(width), rows[0].allSatisfy({ !$0.trimmingCharacters(in: .whitespaces).isEmpty }),
              rows.allSatisfy({ $0.count == width }) else { throw DisplaySurfaceError.invalidText }
        return rows
    }
}

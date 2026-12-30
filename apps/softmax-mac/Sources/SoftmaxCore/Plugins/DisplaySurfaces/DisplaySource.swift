import Foundation

/// Literal source only. Nothing here executes code, reads paths, or applies patches.
public struct DisplayCode: Equatable, Sendable {
    public let text: String
    public let language: String
    public let line: Int
    public init(text: String, language: String = "plain", line: Int = 1) {
        self.text = text; self.language = language; self.line = line
    }
    public func validate() throws {
        try DisplaySourcePolicy.validate(text)
        guard DisplaySourcePolicy.languages.contains(language), (1...text.components(separatedBy: "\n").count).contains(line)
        else { throw DisplaySurfaceError.invalidText }
    }
}

public enum DisplaySourcePolicy {
    public static let maxBytes = 8192
    public static let languages = ["plain", "swift", "python", "javascript", "typescript", "rust", "json", "shell"]
    public static func validate(_ text: String) throws {
        guard !text.isEmpty, text.utf8.count <= maxBytes,
              !text.unicodeScalars.contains(where: { ($0.value < 32 && $0 != "\t" && $0 != "\n" && $0 != "\r") || $0.value == 127 })
        else { throw DisplaySurfaceError.invalidText }
    }
}

public struct DisplayDiff: Equatable, Sendable {
    public let text: String
    public let sideBySide: Bool
    public let review: Bool
    public init(text: String, sideBySide: Bool = false, review: Bool = false) {
        self.text = text; self.sideBySide = sideBySide; self.review = review
    }
    public var hunks: [String] { text.components(separatedBy: "\n").filter { $0.hasPrefix("@@ ") } }
    public func validate() throws {
        try DisplaySourcePolicy.validate(text)
        guard !hunks.isEmpty, hunks.count <= 100 else { throw DisplaySurfaceError.invalidText }
    }
    /// Keep context and headers in both columns. This is a view of a supplied
    /// unified diff, never an inferred diff or a patch application.
    public var columns: (String, String) {
        var left: [String] = [], right: [String] = []
        for line in text.components(separatedBy: "\n") {
            if line.hasPrefix("-") && !line.hasPrefix("---") { left.append(line); right.append("") }
            else if line.hasPrefix("+") && !line.hasPrefix("+++") { left.append(""); right.append(line) }
            else { left.append(line); right.append(line) }
        }
        return (left.joined(separator: "\n"), right.joined(separator: "\n"))
    }
}

/// A log tail, not a terminal emulator. SGR foregrounds are supported; other
/// control sequences (including OSC hyperlinks/clipboard) are discarded, never acted on.
public struct DisplayLog: Equatable, Sendable {
    public struct Run: Equatable, Sendable {
        public var text: String
        public let color: Int?
    }
    public static let maxBytes = 64 * 1024
    public static let maxLines = 2000
    public private(set) var runs: [Run] = []
    private var escape = ""
    private var mode = 0 // 0 text, 1 ESC, 2 CSI, 3 OSC, 4 OSC ESC
    private var color: Int?
    public var text: String { runs.map(\.text).joined() }
    public init() {}
    public mutating func append(_ chunk: String) throws {
        guard chunk.utf8.count <= DisplaySourcePolicy.maxBytes else { throw DisplaySurfaceError.invalidText }
        var pending = ""
        func flush() {
            guard !pending.isEmpty else { return }
            if runs.last?.color == color { runs[runs.count - 1].text += pending }
            else { runs.append(Run(text: pending, color: color)) }
            pending = ""
        }
        for scalar in chunk.unicodeScalars {
            switch mode {
            case 1:
                if scalar == "[" { mode = 2; escape = "" }
                else if scalar == "]" { mode = 3 }
                else { mode = 0 }
            case 2:
                if (0x40...0x7e).contains(scalar.value) {
                    if scalar == "m" {
                        flush()
                        for code in (escape.isEmpty ? "0" : escape).split(separator: ";").compactMap({ Int($0) }) {
                            if code == 0 || code == 39 { color = nil }
                            else if (30...37).contains(code) { color = code - 30 }
                            else if (90...97).contains(code) { color = code - 90 }
                        }
                    }
                    mode = 0; escape = ""
                } else if escape.utf8.count < 128 { escape.unicodeScalars.append(scalar) }
                else { escape = ""; mode = 0 }
            case 3: if scalar.value == 7 { mode = 0 } else if scalar.value == 27 { mode = 4 }
            case 4: mode = scalar == "\\" ? 0 : 3
            default:
                if scalar.value == 27 { mode = 1 }
                else if scalar == "\n" || scalar == "\t" || (scalar.value >= 32 && scalar.value != 127 && !(0x80...0x9f).contains(scalar.value)) {
                    pending.unicodeScalars.append(scalar)
                }
            }
        }
        flush()
        // Evict whole Unicode characters; never cut UTF-8 or retain unbounded SGR runs.
        var bytes = runs.reduce(0) { $0 + $1.text.utf8.count }
        var lines = runs.reduce(0) { $0 + $1.text.filter { $0 == "\n" }.count }
        while !runs.isEmpty && (bytes > Self.maxBytes || lines >= Self.maxLines) {
            let first = runs[0].text.removeFirst()
            bytes -= String(first).utf8.count
            if first == "\n" { lines -= 1 }
            if runs[0].text.isEmpty { runs.removeFirst() }
        }
    }
}

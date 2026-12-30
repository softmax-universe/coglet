import Foundation

/// Literal source only. Nothing here executes code, reads paths, or applies patches.
public struct DisplayCode: Equatable, Sendable {
    public let text: String
    public let language: String
    public let line: Int
    public init(text: String, language: String = "plain", line: Int = 1) {
        self.text = DisplaySourcePolicy.normalized(text); self.language = language; self.line = line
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
    static func normalized(_ text: String) -> String {
        text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
    }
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
        self.text = DisplaySourcePolicy.normalized(text); self.sideBySide = sideBySide; self.review = review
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
        var oldRemaining = 0, newRemaining = 0
        for line in text.components(separatedBy: "\n") {
            if line.hasPrefix("@@ ") {
                let fields = line.split(separator: " ")
                func count(_ range: Substring) -> Int {
                    let parts = range.dropFirst().split(separator: ",", omittingEmptySubsequences: false)
                    return parts.count == 2 ? max(0, Int(parts[1]) ?? 0) : 1
                }
                oldRemaining = fields.count > 2 ? count(fields[1]) : 0
                newRemaining = fields.count > 2 ? count(fields[2]) : 0
            } else if oldRemaining > 0 || newRemaining > 0 {
                // Inside a hunk even --- / +++ are content, not file headers.
                if line.hasPrefix("-") {
                    left.append(line); right.append("")
                    oldRemaining = max(0, oldRemaining - 1)
                    continue
                } else if line.hasPrefix("+") {
                    left.append(""); right.append(line)
                    newRemaining = max(0, newRemaining - 1)
                    continue
                } else if line.hasPrefix(" ") {
                    oldRemaining = max(0, oldRemaining - 1)
                    newRemaining = max(0, newRemaining - 1)
                }
            }
            left.append(line); right.append(line)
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
            if let last = runs.last, last.color == color { runs[runs.count - 1].text += pending }
            else { runs.append(Run(text: pending, color: color)) }
            pending = ""
        }
        for scalar in chunk.unicodeScalars {
            switch mode {
            case 1:
                if scalar == "[" { mode = 2; escape = "" }
                else if "]P_^X".unicodeScalars.contains(scalar) { mode = 3 } // OSC and other control strings
                else if !(0x20...0x2f).contains(scalar.value) { mode = 0 } // intermediates precede one final byte
            case 2:
                if (0x40...0x7e).contains(scalar.value) {
                    if scalar == "m" {
                        flush()
                        var codes = (escape.isEmpty ? "0" : escape).split(separator: ";").compactMap({ Int($0) })[...]
                        while let code = codes.popFirst() {
                            // 256-colour and RGB operands are not colour codes of their own.
                            if code == 38 || code == 48 { codes = codes.dropFirst(codes.first == 5 ? 2 : codes.first == 2 ? 4 : 0); continue }
                            if code == 0 || code == 39 { color = nil }
                            else if (30...37).contains(code) { color = code - 30 }
                            else if (90...97).contains(code) { color = code - 90 }
                        }
                    }
                    mode = 0; escape = ""
                } else if escape.utf8.count < 128 { escape.unicodeScalars.append(scalar) }
                else { escape = ""; mode = 0 }
            // A newline ends an unterminated string, so one stray escape cannot hide the rest of the log.
            case 3, 4:
                if scalar == "\n" { mode = 0; pending.unicodeScalars.append(scalar) }
                else if mode == 4 && scalar == "\\" { mode = 0 }
                else if scalar.value == 7 { mode = 0 }
                else { mode = scalar.value == 27 ? 4 : 3 }
            default:
                if scalar.value == 27 { mode = 1 }
                else if scalar == "\n" || scalar == "\t" || (scalar.value >= 32 && scalar.value != 127 && !(0x80...0x9f).contains(scalar.value)) {
                    pending.unicodeScalars.append(scalar)
                }
            }
        }
        flush()
        // Find one character-safe cut, then remove prefixes in bulk. Removing
        // individual characters from a 64 KiB String repeatedly is quadratic.
        let visible = text
        var bytes = visible.utf8.count
        var lines = visible.filter { $0 == "\n" }.count
        var cut = visible.startIndex
        while cut < visible.endIndex && (bytes > Self.maxBytes || lines >= Self.maxLines) {
            let character = visible[cut]
            bytes -= String(character).utf8.count
            if character == "\n" { lines -= 1 }
            cut = visible.index(after: cut)
        }
        var removed = visible[..<cut].utf8.count
        while removed > 0, !runs.isEmpty {
            let size = runs[0].text.utf8.count
            if size <= removed { runs.removeFirst(); removed -= size }
            else {
                // A cut can fall between combining characters in adjacent SGR
                // runs; decoding at this scalar-safe byte boundary stays valid.
                runs[0].text = String(decoding: runs[0].text.utf8.dropFirst(removed), as: UTF8.self)
                removed = 0
            }
        }
    }
}

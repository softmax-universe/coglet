import Foundation

/// Bounded, single-pass text extraction, not an HTML renderer. Malformed openers
/// consume the remaining input once; they never restart a suffix search.
public enum WebText {
    public struct Extraction: Sendable {
        public let text: String
        public let truncated: Bool
    }

    public static func extract(_ source: String, html: Bool, limit: Int = 8_000) -> String {
        extractResult(source, html: html, limit: limit).text
    }

    public static func extractResult(_ source: String, html: Bool, limit: Int = 8_000) -> Extraction {
        let bytes = Array(source.utf8)
        var output = [UInt8]()
        var index = 0
        var hidden: String?
        func matches(_ token: [UInt8], at offset: Int) -> Bool {
            guard offset + token.count <= bytes.count else { return false }
            return token.indices.allSatisfy { bytes[offset + $0] == token[$0] }
        }
        let scriptEnd = Array("</script".utf8), styleEnd = Array("</style".utf8)
        func rawTextEnd(_ token: [UInt8], at offset: Int) -> Bool {
            guard offset + token.count < bytes.count,
                  token.indices.allSatisfy({
                      let byte = bytes[offset + $0]
                      return ((65...90).contains(byte) ? byte | 32 : byte) == token[$0]
                  }) else { return false }
            let next = bytes[offset + token.count]
            return next == 62 || next == 47 || [9, 10, 12, 13, 32].contains(next)
        }
        while index < bytes.count {
            // Script/style contents are raw text: '<' in JS/CSS must not swallow
            // their closing tag. Fixed-size comparisons keep this scan linear.
            if let hidden, hidden == "script" || hidden == "style",
               !rawTextEnd(hidden == "script" ? scriptEnd : styleEnd, at: index) {
                index += 1
                continue
            }
            if html && bytes[index] == 60 { // <
                if matches([60, 33, 45, 45], at: index) {
                    index += 4
                    while index < bytes.count && !matches([45, 45, 62], at: index) { index += 1 }
                    index = min(bytes.count, index + 3)
                } else {
                    index += 1
                    let closing = index < bytes.count && bytes[index] == 47
                    if closing { index += 1 }
                    var name = [UInt8]()
                    // Only ASCII names matter for suppression, capped to constant space.
                    while index < bytes.count && ((65...90).contains(bytes[index]) || (97...122).contains(bytes[index])) {
                        if name.count < 16 { name.append(bytes[index] | 32) }
                        index += 1
                    }
                    let tag = String(decoding: name, as: UTF8.self)
                    var quote: UInt8?
                    while index < bytes.count {
                        let byte = bytes[index]
                        index += 1
                        if let current = quote {
                            if byte == current { quote = nil }
                        } else if byte == 34 || byte == 39 { quote = byte }
                        else if byte == 62 { break }
                    }
                    if closing && hidden == tag { hidden = nil }
                    else if hidden == nil && !closing && ["script", "style", "noscript", "template"].contains(tag) { hidden = tag }
                }
                if hidden == nil { output.append(32) }
            } else {
                if hidden == nil { output.append(bytes[index]) }
                index += 1
            }
        }
        var text = String(decoding: output, as: UTF8.self)
        if html {
            for (entity, value) in [("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&amp;", "&")] {
                text = text.replacingOccurrences(of: entity, with: value)
            }
        }
        text = text.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
        var result = Array(text.utf8.prefix(max(0, limit)))
        while String(bytes: result, encoding: .utf8) == nil, !result.isEmpty { result.removeLast() }
        return Extraction(text: String(bytes: result, encoding: .utf8) ?? "",
                          truncated: text.utf8.count > max(0, limit))
    }
}

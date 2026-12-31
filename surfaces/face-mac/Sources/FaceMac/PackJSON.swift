import Foundation

/// JSON with the avatar-pack limits. Foundation alone keeps one of two duplicate keys silently and
/// does not bound nesting, so containers are read here and only single tokens by Foundation.
struct PackJSON {
    private let bytes: [UInt8]
    private var at = 0

    init(_ data: Data) { bytes = [UInt8](data) }

    mutating func document() throws -> Any {
        let value = try value(depth: 0)
        try require(next() == nil)
        return value
    }

    private func require(_ ok: Bool) throws {
        if !ok { throw AvatarPackError(reason: "malformed or oversized JSON") }
    }

    /// The next byte that is not white space.
    private mutating func next() -> UInt8? {
        while at < bytes.count, [0x20, 0x09, 0x0a, 0x0d].contains(bytes[at]) { at += 1 }
        return at < bytes.count ? bytes[at] : nil
    }

    private mutating func take(_ character: Unicode.Scalar) -> Bool {
        guard next() == UInt8(ascii: character) else { return false }
        at += 1
        return true
    }

    private mutating func value(depth: Int) throws -> Any {
        try require(depth <= 24)
        if take("{") {
            var object: [String: Any] = [:]
            if take("}") { return object }
            repeat {
                try require(next() == UInt8(ascii: "\""))
                let key = try string()
                try require(object[key] == nil && take(":"))
                object[key] = try value(depth: depth + 1)
            } while take(",")
            try require(take("}"))
            return object
        }
        if take("[") {
            var array: [Any] = []
            if take("]") { return array }
            repeat {
                array.append(try value(depth: depth + 1))
                try require(array.count <= 65_536)
            } while take(",")
            try require(take("]"))
            return array
        }
        if next() == UInt8(ascii: "\"") { return try string() }
        return try scalar()
    }

    private mutating func string() throws -> String {
        let start = at
        at += 1
        while at < bytes.count, bytes[at] != UInt8(ascii: "\"") { at += bytes[at] == UInt8(ascii: "\\") ? 2 : 1 }
        try require(at < bytes.count)
        at += 1
        guard let text = try fragment(start) as? String else { throw AvatarPackError(reason: "invalid text") }
        let lower = text.lowercased()
        try require(text.unicodeScalars.count <= 512 && text.unicodeScalars.allSatisfy { $0.value >= 32 }
            && !["://", "www.", "data:", "javascript:", "file:"].contains { lower.contains($0) })
        return text
    }

    private mutating func scalar() throws -> Any {
        let start = at
        while at < bytes.count, ![0x20, 0x09, 0x0a, 0x0d, UInt8(ascii: ","), UInt8(ascii: "]"), UInt8(ascii: "}")]
            .contains(bytes[at]) { at += 1 }
        let token = String(decoding: bytes[start..<at], as: UTF8.self)
        if token == "true" { return true }
        if token == "false" { return false }
        // Foundation checks the number grammar; the written form decides integer or not.
        _ = try fragment(start)
        if let integer = Int(token), abs(integer.magnitude) <= 1_000_000_000 { return integer }
        guard token.contains(where: { ".eE".contains($0) }), let number = Double(token), abs(number) <= 1e9
        else { throw AvatarPackError(reason: "number outside limits") }
        return number
    }

    private func fragment(_ start: Int) throws -> Any {
        do {
            return try JSONSerialization.jsonObject(with: Data(bytes[start..<at]), options: .fragmentsAllowed)
        } catch { throw AvatarPackError(reason: "malformed or oversized JSON") }
    }
}

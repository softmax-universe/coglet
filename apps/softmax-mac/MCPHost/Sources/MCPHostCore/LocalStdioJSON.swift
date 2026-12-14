import Foundation
import MCPHostPlatform
#if canImport(Darwin)
import Darwin
#elseif canImport(Glibc)
import Glibc
#elseif canImport(Musl)
import Musl
#endif
#if canImport(CryptoKit)
import CryptoKit
#elseif canImport(Crypto)
import Crypto
#endif

// MARK: - JSON byte helpers

enum LocalStdioJSON {
    static func isWhitespace(_ b: UInt8) -> Bool { b == 0x20 || b == 0x0A || b == 0x0D || b == 0x09 }

    /// Removes insignificant whitespace outside strings from already-valid JSON,
    /// so the value fits on one line without otherwise changing a byte.
    static func minify(_ bytes: [UInt8]) -> [UInt8] {
        var out: [UInt8] = []
        out.reserveCapacity(bytes.count)
        var inString = false, escaped = false
        for b in bytes {
            if inString {
                out.append(b)
                if escaped { escaped = false } else if b == 0x5C { escaped = true } else if b == 0x22 { inString = false }
            } else if b == 0x22 {
                inString = true
                out.append(b)
            } else if !isWhitespace(b) {
                out.append(b)
            }
        }
        return out
    }

    /// Byte ranges of the values of a top-level JSON object's members. Input
    /// must already be validated JSON. Returns nil for non-objects or duplicate keys.
    static func topLevelMembers(_ b: [UInt8]) -> [String: Range<Int>]? {
        var i = 0
        func skipWS() { while i < b.count, isWhitespace(b[i]) { i += 1 } }
        func skipString() -> Bool {
            guard i < b.count, b[i] == 0x22 else { return false }
            i += 1
            while i < b.count {
                if b[i] == 0x5C { i += 2; continue }
                if b[i] == 0x22 { i += 1; return true }
                i += 1
            }
            return false
        }
        func skipValue() -> Bool {
            guard i < b.count else { return false }
            switch b[i] {
            case 0x22: return skipString()
            case 0x7B, 0x5B:
                var depth = 0
                while i < b.count {
                    switch b[i] {
                    case 0x22: if !skipString() { return false }; continue
                    case 0x7B, 0x5B: depth += 1
                    case 0x7D, 0x5D: depth -= 1
                    default: break
                    }
                    i += 1
                    if depth == 0 { return true }
                }
                return false
            default:
                while i < b.count, b[i] != 0x2C, b[i] != 0x7D, b[i] != 0x5D, !isWhitespace(b[i]) { i += 1 }
                return true
            }
        }

        var members: [String: Range<Int>] = [:]
        skipWS()
        guard i < b.count, b[i] == 0x7B else { return nil }
        i += 1
        while true {
            skipWS()
            guard i < b.count else { return nil }
            if b[i] == 0x7D { return members }
            let keyStart = i
            guard skipString() else { return nil }
            let rawKey = Array(b[(keyStart + 1)..<(i - 1)])
            let key: String
            if rawKey.contains(0x5C) {
                guard let decoded = try? JSONSerialization.jsonObject(with: Data(b[keyStart..<i]), options: [.fragmentsAllowed]) as? String else { return nil }
                key = decoded
            } else {
                key = String(decoding: rawKey, as: UTF8.self)
            }
            skipWS()
            guard i < b.count, b[i] == 0x3A else { return nil }
            i += 1
            skipWS()
            let valueStart = i
            guard skipValue() else { return nil }
            guard members.updateValue(valueStart..<i, forKey: key) == nil else { return nil }
            skipWS()
            guard i < b.count else { return nil }
            if b[i] == 0x2C { i += 1 }
        }
    }
}

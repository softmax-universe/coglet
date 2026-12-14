import Foundation

// MARK: - Strict Float-Free Wire Value & JSON Parser

/// Strict representation of wire payloads that distinguishes integers from IEEE-754 floats
/// so float-free milli-coordinate enforcement never silently coerces `5000.0` or `0.5`.
public enum OverlayWireValue: Equatable, Sendable {
    case null
    case bool(Bool)
    case int(Int64)
    case uint(UInt64)
    case float(Double)
    case string(String)
    case array([OverlayWireValue])
    case map([String: OverlayWireValue])

    /// Parses strict RFC 8259 JSON, classifying any number containing `.`, `e`, or `E` as `.float`.
    public static func parseJSON(_ data: Data) throws -> OverlayWireValue {
        var parser = StrictJSONParser(bytes: Array(data))
        let value = try parser.parseValue()
        parser.skipWhitespace()
        guard parser.isAtEnd else {
            throw OverlayError.invalidArgument("trailing bytes in JSON payload")
        }
        return value
    }

    public static func parseJSON(_ string: String) throws -> OverlayWireValue {
        try parseJSON(Data(string.utf8))
    }
}

private struct StrictJSONParser {
    let bytes: [UInt8]
    var index: Int = 0

    var isAtEnd: Bool { index >= bytes.count }

    mutating func skipWhitespace() {
        while index < bytes.count {
            switch bytes[index] {
            case 0x20, 0x09, 0x0A, 0x0D:
                index += 1
            default:
                return
            }
        }
    }

    mutating func parseValue(depth: Int = 0) throws -> OverlayWireValue {
        guard depth <= 32 else {
            throw OverlayError.invalidArgument("payload nesting depth exceeded")
        }
        skipWhitespace()
        guard index < bytes.count else {
            throw OverlayError.invalidArgument("unexpected end of JSON payload")
        }
        switch bytes[index] {
        case 0x7B: // {
            return try parseObject(depth: depth + 1)
        case 0x5B: // [
            return try parseArray(depth: depth + 1)
        case 0x22: // "
            return .string(try parseString())
        case 0x74: // true
            try expectLiteral("true")
            return .bool(true)
        case 0x66: // false
            try expectLiteral("false")
            return .bool(false)
        case 0x6E: // null
            try expectLiteral("null")
            return .null
        case 0x2D, 0x30...0x39:
            return try parseNumber()
        default:
            throw OverlayError.invalidArgument("unexpected token in JSON payload")
        }
    }

    mutating func parseObject(depth: Int) throws -> OverlayWireValue {
        index += 1 // {
        skipWhitespace()
        var result: [String: OverlayWireValue] = [:]
        if !isAtEnd && bytes[index] == 0x7D { // }
            index += 1
            return .map(result)
        }
        while true {
            skipWhitespace()
            guard !isAtEnd && bytes[index] == 0x22 else {
                throw OverlayError.invalidArgument("expected string key in JSON object")
            }
            let key = try parseString()
            if result[key] != nil {
                throw OverlayError.invalidArgument("duplicate key '\(key)' in JSON object")
            }
            skipWhitespace()
            guard !isAtEnd && bytes[index] == 0x3A else { // :
                throw OverlayError.invalidArgument("expected ':' after key '\(key)'")
            }
            index += 1
            result[key] = try parseValue(depth: depth)
            skipWhitespace()
            guard !isAtEnd else {
                throw OverlayError.invalidArgument("unterminated JSON object")
            }
            if bytes[index] == 0x7D { // }
                index += 1
                return .map(result)
            }
            guard bytes[index] == 0x2C else { // ,
                throw OverlayError.invalidArgument("expected ',' or '}' in JSON object")
            }
            index += 1
        }
    }

    mutating func parseArray(depth: Int) throws -> OverlayWireValue {
        index += 1 // [
        skipWhitespace()
        var items: [OverlayWireValue] = []
        if !isAtEnd && bytes[index] == 0x5D { // ]
            index += 1
            return .array(items)
        }
        while true {
            items.append(try parseValue(depth: depth))
            skipWhitespace()
            guard !isAtEnd else {
                throw OverlayError.invalidArgument("unterminated JSON array")
            }
            if bytes[index] == 0x5D { // ]
                index += 1
                return .array(items)
            }
            guard bytes[index] == 0x2C else { // ,
                throw OverlayError.invalidArgument("expected ',' or ']' in JSON array")
            }
            index += 1
        }
    }

    mutating func parseString() throws -> String {
        let start = index
        index += 1 // opening "
        while index < bytes.count {
            let b = bytes[index]
            if b == 0x5C { // backslash
                index += 2
                continue
            }
            if b == 0x22 { // closing "
                index += 1
                let slice = Data(bytes[start..<index])
                guard let decoded = try? JSONDecoder().decode(String.self, from: slice) else {
                    throw OverlayError.invalidArgument("invalid JSON string escape")
                }
                return decoded
            }
            index += 1
        }
        throw OverlayError.invalidArgument("unterminated JSON string")
    }

    mutating func parseNumber() throws -> OverlayWireValue {
        let start = index
        var isFloat = false
        if bytes[index] == 0x2D { index += 1 }
        let digitsStart = index
        while index < bytes.count && (0x30...0x39).contains(bytes[index]) {
            index += 1
        }
        guard index > digitsStart else {
            throw OverlayError.invalidArgument("invalid number in JSON payload")
        }
        if index < bytes.count && bytes[index] == 0x2E { // .
            isFloat = true
            index += 1
            let fracStart = index
            while index < bytes.count && (0x30...0x39).contains(bytes[index]) {
                index += 1
            }
            guard index > fracStart else {
                throw OverlayError.invalidArgument("invalid fractional number in JSON payload")
            }
        }
        if index < bytes.count && (bytes[index] == 0x65 || bytes[index] == 0x45) { // e/E
            isFloat = true
            index += 1
            if index < bytes.count && (bytes[index] == 0x2B || bytes[index] == 0x2D) {
                index += 1
            }
            let expStart = index
            while index < bytes.count && (0x30...0x39).contains(bytes[index]) {
                index += 1
            }
            guard index > expStart else {
                throw OverlayError.invalidArgument("invalid exponent in JSON payload")
            }
        }
        guard let token = String(bytes: bytes[start..<index], encoding: .utf8) else {
            throw OverlayError.invalidArgument("invalid number encoding")
        }
        if isFloat {
            guard let dbl = Double(token) else {
                throw OverlayError.invalidArgument("invalid float '\(token)'")
            }
            return .float(dbl)
        }
        if let signed = Int64(token) {
            return .int(signed)
        }
        if let unsigned = UInt64(token) {
            return .uint(unsigned)
        }
        throw OverlayError.invalidArgument("integer out of range '\(token)'")
    }

    mutating func expectLiteral(_ literal: String) throws {
        let expected = Array(literal.utf8)
        guard index + expected.count <= bytes.count else {
            throw OverlayError.invalidArgument("unexpected end of JSON literal")
        }
        for offset in 0..<expected.count {
            guard bytes[index + offset] == expected[offset] else {
                throw OverlayError.invalidArgument("unexpected JSON literal")
            }
        }
        index += expected.count
    }
}

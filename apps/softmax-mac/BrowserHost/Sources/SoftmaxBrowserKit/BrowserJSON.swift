import Foundation
import CoreFoundation

/// Float-free JSON value for the internal host<->extension bridge. The bridge
/// never carries floating point numbers, so any non-integral number is a
/// protocol violation rather than something to round.
public indirect enum BrowserJSON: Sendable, Equatable {
    case null
    case bool(Bool)
    case int(Int64)
    case string(String)
    case array([BrowserJSON])
    case object([String: BrowserJSON])

    public subscript(key: String) -> BrowserJSON? {
        if case .object(let fields) = self { return fields[key] }
        return nil
    }

    public var stringValue: String? {
        if case .string(let value) = self { return value }
        return nil
    }

    public var intValue: Int64? {
        if case .int(let value) = self { return value }
        return nil
    }

    public var objectValue: [String: BrowserJSON]? {
        if case .object(let value) = self { return value }
        return nil
    }

    public var arrayValue: [BrowserJSON]? {
        if case .array(let value) = self { return value }
        return nil
    }

    /// Parses bounded UTF-8 JSON. Rejects floats, integers beyond Int64 and
    /// anything that is not valid JSON.
    public static func parse(_ data: Data, maxBytes: Int) throws -> BrowserJSON {
        guard data.count <= maxBytes else { throw BrowserBridgeError.resourceExhausted("message too large") }
        let any: Any
        do {
            any = try JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
        } catch {
            throw BrowserBridgeError.invalidArgument("malformed JSON")
        }
        return try convert(any, depth: 0)
    }

    private static func convert(_ any: Any, depth: Int) throws -> BrowserJSON {
        guard depth <= 24 else { throw BrowserBridgeError.invalidArgument("JSON nesting too deep") }
        if any is NSNull { return .null }
        if let string = any as? String { return .string(string) }
        if let number = any as? NSNumber {
            if CFGetTypeID(number) == CFBooleanGetTypeID() { return .bool(number.boolValue) }
            let encoding = String(cString: number.objCType)
            guard encoding != "f", encoding != "d" else {
                throw BrowserBridgeError.invalidArgument("floating point numbers are not allowed")
            }
            // Do not use uint64Value to range-check signed values: -1 converts to
            // UInt64.max and would incorrectly reject upward scroll deltas.
            guard let integer = Int64(number.stringValue) else {
                throw BrowserBridgeError.invalidArgument("integer out of range")
            }
            return .int(integer)
        }
        if let array = any as? [Any] { return .array(try array.map { try convert($0, depth: depth + 1) }) }
        if let object = any as? [String: Any] {
            var out: [String: BrowserJSON] = [:]
            for (key, value) in object { out[key] = try convert(value, depth: depth + 1) }
            return .object(out)
        }
        throw BrowserBridgeError.invalidArgument("unsupported JSON value")
    }

    public func serialized() throws -> Data {
        guard case .object = self else {
            throw BrowserBridgeError.internalError("only objects are serialized")
        }
        do {
            return try JSONSerialization.data(
                withJSONObject: foundationValue(),
                options: [.sortedKeys, .withoutEscapingSlashes]
            )
        } catch {
            throw BrowserBridgeError.internalError("JSON encode failed")
        }
    }

    private func foundationValue() -> Any {
        switch self {
        case .null: return NSNull()
        case .bool(let value): return NSNumber(value: value)
        case .int(let value): return NSNumber(value: value)
        case .string(let value): return value
        case .array(let values): return values.map { $0.foundationValue() }
        case .object(let fields): return fields.mapValues { $0.foundationValue() }
        }
    }
}

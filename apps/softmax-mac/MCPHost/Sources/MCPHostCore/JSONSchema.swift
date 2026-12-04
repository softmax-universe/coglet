import Foundation
import CoreFoundation

/// Deliberately closed JSON Schema profile for host-reviewed tool manifests.
/// Unsupported assertions and external references reject the PIN at startup;
/// silently ignoring an assertion would grant wider arguments than reviewed.
public enum MCPJSONSchema {
    private static let supported: Set<String> = ["$schema", "$id", "$defs", "definitions", "$ref", "title", "description", "default", "examples", "deprecated", "readOnly", "writeOnly", "type", "properties", "required", "additionalProperties", "items", "prefixItems", "minItems", "maxItems", "uniqueItems", "minLength", "maxLength", "pattern", "enum", "const", "minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum", "multipleOf", "allOf", "anyOf", "oneOf", "not", "minProperties", "maxProperties"]
    public static func checkSchema(_ schemaJSON: String) throws {
        let root = try JSONSerialization.jsonObject(with: Data(schemaJSON.utf8), options: [.fragmentsAllowed])
        try check(root, depth: 0)
    }
    private static func check(_ schema: Any, depth: Int) throws {
        guard depth < 32 else { throw MCPFailure("invalid_argument", "schema depth") }
        if schema is Bool { return }
        guard let object = schema as? [String: Any], Set(object.keys).isSubset(of: supported) else {
            throw MCPFailure("invalid_argument", "unsupported JSON Schema keyword")
        }
        if let reference = object["$ref"] as? String, !reference.hasPrefix("#/") { throw MCPFailure("invalid_argument", "external schema reference") }
        for key in ["properties", "$defs", "definitions"] {
            if let value = object[key] {
                guard let map = value as? [String: Any] else { throw MCPFailure("invalid_argument", "schema map") }
                for nested in map.values { try check(nested, depth: depth + 1) }
            }
        }
        for key in ["items", "additionalProperties", "not"] {
            if let nested = object[key] { try check(nested, depth: depth + 1) }
        }
        for key in ["prefixItems", "allOf", "anyOf", "oneOf"] {
            if let value = object[key] {
                guard let array = value as? [Any], !array.isEmpty else { throw MCPFailure("invalid_argument", "schema array") }
                for nested in array { try check(nested, depth: depth + 1) }
            }
        }
        if let types = object["type"] {
            let list = (types as? String).map { [$0] } ?? (types as? [String] ?? [])
            guard !list.isEmpty, Set(list).isSubset(of: ["object", "array", "string", "integer", "number", "boolean", "null"]) else {
                throw MCPFailure("invalid_argument", "schema type")
            }
        }
        if let required = object["required"], !(required is [String]) { throw MCPFailure("invalid_argument", "schema required") }
        for key in ["minItems", "maxItems", "minLength", "maxLength", "minProperties", "maxProperties"] {
            if let value = object[key] {
                guard let number = value as? NSNumber, !isBoolean(number), number.doubleValue >= 0,
                      number.doubleValue.rounded() == number.doubleValue else { throw MCPFailure("invalid_argument", "schema bound") }
            }
        }
        for key in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum", "multipleOf"] {
            if let value = object[key] {
                guard let number = value as? NSNumber, !isBoolean(number), number.doubleValue.isFinite,
                      key != "multipleOf" || number.doubleValue > 0 else { throw MCPFailure("invalid_argument", "schema number") }
            }
        }
        if let pattern = object["pattern"] {
            guard let string = pattern as? String else { throw MCPFailure("invalid_argument", "schema pattern") }
            _ = try NSRegularExpression(pattern: string)
        }
        if let values = object["enum"], !(values is [Any]) { throw MCPFailure("invalid_argument", "schema enum") }
    }
    public static func validate(_ argsJSON: String, schemaJSON: String) throws {
        do {
            let root = try JSONSerialization.jsonObject(with: Data(schemaJSON.utf8), options: [.fragmentsAllowed])
            let value = try JSONSerialization.jsonObject(with: Data(argsJSON.utf8), options: [.fragmentsAllowed])
            // MCP tools/call arguments are objects, including a zero-property object.
            guard value is [String: Any], try matches(value, schema: root, root: root, depth: 0) else {
                throw MCPFailure("invalid_argument", "arguments do not match pinned schema")
            }
        } catch let error as MCPFailure { throw error }
        catch { throw MCPFailure("invalid_argument", "invalid argument JSON") }
    }
    private static func isBoolean(_ number: NSNumber) -> Bool { CFGetTypeID(number) == CFBooleanGetTypeID() }
    private static func type(_ value: Any, _ name: String) -> Bool {
        switch name {
        case "object": return value is [String: Any]
        case "array": return value is [Any]
        case "string": return value is String
        case "null": return value is NSNull
        case "boolean": return (value as? NSNumber).map(isBoolean) ?? false
        case "number": return (value as? NSNumber).map { !isBoolean($0) } ?? false
        case "integer": return (value as? NSNumber).map { !isBoolean($0) && $0.doubleValue.rounded() == $0.doubleValue } ?? false
        default: return false
        }
    }
    private static func equal(_ a: Any, _ b: Any) -> Bool {
        if let x = a as? NSNumber, let y = b as? NSNumber, isBoolean(x) != isBoolean(y) { return false }
        return NSDictionary(dictionary: ["v": a]).isEqual(to: ["v": b])
    }
    private static func matches(_ value: Any, schema: Any, root: Any, depth: Int) throws -> Bool {
        guard depth < 64 else { throw MCPFailure("invalid_argument", "schema reference depth") }
        if let boolean = schema as? NSNumber, isBoolean(boolean) { return boolean.boolValue }
        guard let object = schema as? [String: Any] else { return false }
        if let ref = object["$ref"] as? String {
            var target = root
            for part in ref.dropFirst(2).split(separator: "/", omittingEmptySubsequences: false) {
                let key = part.replacingOccurrences(of: "~1", with: "/").replacingOccurrences(of: "~0", with: "~")
                guard let map = target as? [String: Any], let next = map[key] else { return false }; target = next
            }
            guard try matches(value, schema: target, root: root, depth: depth + 1) else { return false }
        }
        if let t = object["type"] {
            let names = (t as? String).map { [$0] } ?? (t as? [String] ?? [])
            if !names.contains(where: { type(value, $0) }) { return false }
        }
        if let values = object["enum"] as? [Any], !values.contains(where: { equal(value, $0) }) { return false }
        if let constant = object["const"], !equal(value, constant) { return false }
        for key in ["allOf", "anyOf", "oneOf"] {
            if let list = object[key] as? [Any] {
                var count = 0
                for nested in list { if try matches(value, schema: nested, root: root, depth: depth + 1) { count += 1 } }
                if (key == "allOf" && count != list.count) || (key == "anyOf" && count == 0) || (key == "oneOf" && count != 1) { return false }
            }
        }
        if let nested = object["not"], try matches(value, schema: nested, root: root, depth: depth + 1) { return false }
        func within(_ count: Int, _ minimum: String, _ maximum: String) -> Bool {
            if let n = object[minimum] as? NSNumber, Double(count) < n.doubleValue { return false }
            if let n = object[maximum] as? NSNumber, Double(count) > n.doubleValue { return false }
            return true
        }
        if let map = value as? [String: Any] {
            guard within(map.count, "minProperties", "maxProperties") else { return false }
            let properties = object["properties"] as? [String: Any] ?? [:]
            for key in object["required"] as? [String] ?? [] where map[key] == nil { return false }
            for (key, item) in map {
                if let nested = properties[key] {
                    if try !matches(item, schema: nested, root: root, depth: depth + 1) { return false }
                } else if let additional = object["additionalProperties"], try !matches(item, schema: additional, root: root, depth: depth + 1) { return false }
            }
        }
        if let array = value as? [Any] {
            guard within(array.count, "minItems", "maxItems") else { return false }
            if object["uniqueItems"] as? Bool == true {
                for i in array.indices { for j in array.indices where j < i { if equal(array[i], array[j]) { return false } } }
            }
            let prefix = object["prefixItems"] as? [Any] ?? []
            for (i, item) in array.enumerated() {
                if i < prefix.count {
                    if try !matches(item, schema: prefix[i], root: root, depth: depth + 1) { return false }
                } else if let nested = object["items"], try !matches(item, schema: nested, root: root, depth: depth + 1) { return false }
            }
        }
        if let string = value as? String {
            guard within(string.unicodeScalars.count, "minLength", "maxLength") else { return false }
            if let pattern = object["pattern"] as? String, string.range(of: pattern, options: .regularExpression) == nil { return false }
        }
        if let number = value as? NSNumber, !isBoolean(number) {
            let n = number.decimalValue
            for key in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum", "multipleOf"] {
                guard let bound = object[key] as? NSNumber else { continue }
                let b = bound.decimalValue
                if key == "minimum" && n < b || key == "maximum" && n > b || key == "exclusiveMinimum" && n <= b || key == "exclusiveMaximum" && n >= b { return false }
                if key == "multipleOf" {
                    var quotient = n / b, rounded = Decimal()
                    NSDecimalRound(&rounded, &quotient, 0, .plain)
                    if quotient != rounded { return false }
                }
            }
        }
        return true
    }
}

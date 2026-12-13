import CogletTypes

/// Product messages share SDK wire values while selecting only the app schema.
public protocol AppCBORMessage: CBORConvertible {
    static var schemaRule: Swift.String { get }
}

extension AppCBORMessage {
    public func toCBOR() throws -> [Swift.UInt8] {
        try AppCBORCodec.encode(rule: Self.schemaRule, value: cborValue(depth: 0))
    }
    public static func fromCBOR(_ bytes: [Swift.UInt8]) throws -> Self {
        try Self.init(cborValue: AppCBORCodec.decode(rule: Self.schemaRule, bytes: bytes), depth: 0)
    }
}

public enum AppCBORCodec {
    public static func encode(rule: Swift.String, value: CBORValue) throws -> [Swift.UInt8] {
        try CBORCodec.encode(rule: rule, value: value, registry: GeneratedSchema.rules)
    }
    public static func decode(rule: Swift.String, bytes: [Swift.UInt8]) throws -> CBORValue {
        try CBORCodec.decode(rule: rule, bytes: bytes, registry: GeneratedSchema.rules)
    }
    public static func validate(_ rule: Swift.String, _ value: CBORValue) throws {
        try CBORCodec.validate(rule, value, registry: GeneratedSchema.rules)
    }
    internal static func validateNode(_ node: SchemaNode, _ value: CBORValue) throws {
        try CBORCodec.validateNode(node, value, registry: GeneratedSchema.rules)
    }
    internal static func checkDepth(_ depth: Swift.Int) throws {
        try CBORCodec.checkDepth(depth)
    }
    internal static func field(_ entries: [CBORMapEntry], _ key: Swift.String) -> CBORValue? {
        entries.first { $0.key.utf8.elementsEqual(key.utf8) }?.value
    }
    internal static func required(_ value: CBORValue?) throws -> CBORValue {
        guard let value else { throw CBORFailure.invalid("missing field") }
        return value
    }
}

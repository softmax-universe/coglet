import XCTest
import CogletTypes

final class SchemaRegistryTests: XCTestCase {
    func testExplicitRegistryOwnsNestedReferencesAndDoesNotChangeBuiltins() throws {
        // Deliberately collide with a built-in rule, including through container edges.
        let registry: [String: SchemaNode] = [
            "common::uint64": .boolean,
            "alias": .intersection([.reference("common::uint64"), .defaultValue(.boolean)]),
            "item": .record([.init(name: "flag", optional: false, node: .reference("alias"))]),
            "root": .union([.literal(.null), .boundedArray(1, 2, .reference("item"))])
        ]
        let value = CBORValue.array([.map([.init("flag", .boolean(true))])])
        let bytes = try CBORCodec.encode(rule: "root", value: value, registry: registry)
        XCTAssertEqual(try CBORCodec.decode(rule: "root", bytes: bytes, registry: registry), value)
        XCTAssertNoThrow(try CBORCodec.validateNode(.reference("root"), value, registry: registry))
        XCTAssertThrowsError(try CBORCodec.validate("root", .array([.map([.init("flag", .unsigned(1))])]), registry: registry))
        XCTAssertThrowsError(try CBORCodec.validate("common::uint64", .boolean(true)))
        XCTAssertNoThrow(try CBORCodec.validate("common::uint64", .unsigned(1)))
        XCTAssertThrowsError(try CBORCodec.validate("common::uint64", .unsigned(1), registry: registry))
    }

    func testExplicitRegistryNeverFallsBackForMissingRulesOrReferences() throws {
        let registry: [String: SchemaNode] = ["root": .reference("common::uint64")]
        XCTAssertThrowsError(try CBORCodec.validate("common::uint64", .unsigned(1), registry: registry))
        XCTAssertThrowsError(try CBORCodec.encode(rule: "root", value: .unsigned(1), registry: registry))
        XCTAssertThrowsError(try CBORCodec.decode(rule: "root", bytes: [1], registry: registry))
        XCTAssertThrowsError(try CBORCodec.validateNode(.reference("root"), .unsigned(1), registry: registry))
    }

    func testPublicTupleAndMapSchemasUseProvidedRegistry() throws {
        let registry: [String: SchemaNode] = [
            "value": .literal(.text("product")),
            "tuple": .tuple([.init(min: 1, max: 1, node: .reference("value"))]),
            "map": .boundedMap(1, 1, .text, .reference("tuple")),
            "record": .openRecord([.init(name: "fixed", optional: false, node: .reference("value"))],
                                  1, 1, .text, .reference("tuple"))
        ]
        XCTAssertNoThrow(try CBORCodec.validate("map", .map([.init("key", .array([.text("product")]))]), registry: registry))
        XCTAssertNoThrow(try CBORCodec.validate("record", .map([
            .init("fixed", .text("product")), .init("rest", .array([.text("product")]))]), registry: registry))
        XCTAssertThrowsError(try CBORCodec.validate("map", .map([.init("key", .array([.boolean(true)]))]), registry: registry))
    }

    func testExplicitRegistryRetainsProfileAndRecursionLimits() throws {
        let registry: [String: SchemaNode] = ["cycle": .reference("cycle"), "text": .text]
        XCTAssertThrowsError(try CBORCodec.validate("cycle", .null, registry: registry))
        XCTAssertThrowsError(try CBORCodec.decode(rule: "text", bytes: [0x78, 1, 0x61], registry: registry))
        let duplicate = CBORValue.map([.init("a", .null), .init("a", .null)])
        XCTAssertThrowsError(try CBORCodec.validateNode(.record([]), duplicate, registry: [:]))
        var deep = CBORValue.null
        for _ in 0...CBORCodec.maxDepth { deep = .array([deep]) }
        XCTAssertThrowsError(try CBORCodec.validateNode(.literal(deep), deep, registry: [:]))
    }
}

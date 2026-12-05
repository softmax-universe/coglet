import XCTest
@testable import MCPHostCore

final class JSONSchemaPrecisionTests: XCTestCase {
    private func schema(_ rule: String) -> String {
        #"{"type":"object","properties":{"n":\#(rule)},"required":["n"],"additionalProperties":false}"#
    }
    func testIntegerAdmissionDoesNotRoundFractions() throws {
        let integer = schema(#"{"type":"integer"}"#)
        for token in ["10000000000000000.5", "-10000000000000000.5", "9007199254740993.5", "1.00000000000000000000000000000000000000001"] {
            XCTAssertThrowsError(try MCPJSONSchema.validate("{\"n\":\(token)}", schemaJSON: integer), token)
        }
        for token in ["9007199254740993", "9223372036854775807", "10000000000000000", "1.0", "1e2", "-0.0"] {
            XCTAssertNoThrow(try MCPJSONSchema.validate("{\"n\":\(token)}", schemaJSON: integer), token)
        }
    }
    func testNumberAdmissionAndSchemaBoundsFailClosedOnPrecisionLoss() throws {
        let number = schema(#"{"type":"number"}"#)
        for token in ["1e-999", "1.00000000000000000000000000000000000000001"] {
            XCTAssertThrowsError(try MCPJSONSchema.validate("{\"n\":\(token)}", schemaJSON: number), token)
            XCTAssertThrowsError(try MCPJSONSchema.checkSchema(schema("{\"minimum\":\(token)}")), token)
        }
        XCTAssertNoThrow(try MCPJSONSchema.validate(#"{"n":9007199254740993.5}"#, schemaJSON: number))
        XCTAssertNoThrow(try MCPJSONSchema.validate(#"{"n":10000000000000000.5}"#, schemaJSON: number))
        XCTAssertThrowsError(try MCPJSONSchema.checkSchema(#"{"minItems":10000000000000000.5}"#))
        XCTAssertThrowsError(try MCPJSONSchema.validate(#"{"n":10000000000000000.5}"#, schemaJSON: schema(#"{"maximum":10000000000000000}"#)))
    }
    func testNumericEqualityIsExactInsideContainers() throws {
        for rule in [#"{"const":{"v":10000000000000000}}"#, #"{"enum":[{"v":10000000000000000}]}"#] {
            XCTAssertThrowsError(try MCPJSONSchema.validate(#"{"n":{"v":10000000000000000.5}}"#, schemaJSON: schema(rule)))
            XCTAssertNoThrow(try MCPJSONSchema.validate(#"{"n":{"v":10000000000000000}}"#, schemaJSON: schema(rule)))
        }
        XCTAssertNoThrow(try MCPJSONSchema.validate(#"{"n":[10000000000000000,10000000000000000.5]}"#, schemaJSON: schema(#"{"uniqueItems":true}"#)))
        XCTAssertThrowsError(try MCPJSONSchema.validate(#"{"n":[1,1.0]}"#, schemaJSON: schema(#"{"uniqueItems":true}"#)))
        XCTAssertThrowsError(try MCPJSONSchema.validate(#"{"n":[1]}"#, schemaJSON: schema(#"{"const":[true]}"#)))
    }
    func testMultipleOfAndQuotedNumbers() throws {
        for args in [#"{"n":{"__coglet_exact_number":"1"}}"#, #"{"n":{"\u005f_coglet_exact_number":"1"}}"#, #"{"n":01}"#, #"{"n":1e+}"#] {
            XCTAssertThrowsError(try MCPJSONSchema.validate(args, schemaJSON: schema(#"{"type":"integer"}"#)))
        }
        for rule in [#"{"not":{"multipleOf":1e-127}}"#, #"{"oneOf":[true,{"multipleOf":1e-127}]}"#] {
            let pinned = schema(rule)
            XCTAssertNoThrow(try MCPJSONSchema.checkSchema(pinned))
            XCTAssertThrowsError(try MCPJSONSchema.validate(#"{"n":1e127}"#, schemaJSON: pinned))
        }
        XCTAssertNoThrow(try MCPJSONSchema.validate(#"{"n":0.3}"#, schemaJSON: schema(#"{"multipleOf":0.1}"#)))
        XCTAssertThrowsError(try MCPJSONSchema.validate(#"{"n":100000000000000000000000000000000000000}"#, schemaJSON: schema(#"{"multipleOf":0.3}"#)))
        XCTAssertNoThrow(try MCPJSONSchema.validate(#"{"n":"9007199254740993.5 \" 1e999"}"#, schemaJSON: schema(#"{"type":"string"}"#)))
    }
}

import XCTest
import CogletTypes
import SoftmaxAppSurface

// A permissive conversion proves that the protocol defaults themselves select
// the product schema, independently of generated init/cborValue validation.
private struct UncheckedAppEmpty: AppCBORMessage {
    static let schemaRule = "app-empty"
    let value: CBORValue
    init(cborValue: CBORValue, depth: Int) throws { value = cborValue }
    func cborValue(depth: Int) throws -> CBORValue { value }
}

final class SharedCBORTests: XCTestCase {
    func testGeneratedMessagesUseSDKValuesAndConversionsDirectly() throws {
        let shared = CBORValue.map([.init("window", .text("settings")), .init("control", .text("search"))])
        let message = try AppFocusArgs(cborValue: shared)
        // This assignment and generic constraint require exact SDK type identity.
        let control: CogletTypes.CBORValue = message.control
        XCTAssertEqual(control, .text("search"))
        func sdkValue<T: CogletTypes.CBORConvertible>(_ value: T) throws -> CogletTypes.CBORValue {
            try value.cborValue(depth: 0)
        }
        let encoded = try CBORCodec.encodeProfile(shared)
        XCTAssertEqual(try sdkValue(message), try message.cborValue())
        XCTAssertEqual(try message.toCBOR(), encoded)
        XCTAssertEqual(try AppFocusArgs.fromCBOR(encoded).control, control)
    }

    func testProductRulesAndSDKRulesRemainIsolated() throws {
        let empty = CBORValue.map([])
        XCTAssertEqual(try AppCBORCodec.encode(rule: "app-empty", value: empty), [0xa0])
        XCTAssertThrowsError(try CBORCodec.validate("app-empty", empty))
        XCTAssertThrowsError(try AppCBORCodec.validate("common::uint64", .unsigned(1)))
        XCTAssertThrowsError(try AppCBORCodec.decode(rule: "common::uint64", bytes: [1]))
        XCTAssertNoThrow(try CBORCodec.validate("common::uint64", .unsigned(1)))
        let window = CBORValue.map([.init("window", .text("about"))])
        XCTAssertNoThrow(try AppCBORCodec.validate("app-window-args", window))
        XCTAssertThrowsError(try AppCBORCodec.validate("app-location", window))
    }

    func testGeneratedConversionsValidateProductReferencesAndClosedRecords() throws {
        let oversized = String(repeating: "é", count: 65) // app-id is at most 128 UTF-8 bytes.
        let invalid = AppFocusArgs(window: .variant3("settings"), control: .text(oversized))
        XCTAssertThrowsError(try invalid.cborValue())
        XCTAssertThrowsError(try invalid.toCBOR())
        let raw = try CBORCodec.encodeProfile(.map([
            .init("window", .text("settings")), .init("control", .text(oversized))]))
        XCTAssertThrowsError(try AppFocusArgs.fromCBOR(raw))
        XCTAssertThrowsError(try AppWindow.variant3("about").toCBOR())
        XCTAssertThrowsError(try AppEmpty.fromCBOR(CBORCodec.encodeProfile(.map([.init("extra", .null)]))))
    }

    func testProductProtocolDefaultsValidateBothDirectionsWithSharedFailures() throws {
        let valid = try UncheckedAppEmpty(cborValue: .map([]), depth: 0)
        XCTAssertEqual(try valid.toCBOR(), [0xa0])
        XCTAssertEqual(try UncheckedAppEmpty.fromCBOR([0xa0]).value, .map([]))
        let invalid = try UncheckedAppEmpty(cborValue: .map([.init("extra", .null)]), depth: 0)
        XCTAssertThrowsError(try invalid.toCBOR()) { error in
            XCTAssertTrue(error is CogletTypes.CBORFailure)
        }
        XCTAssertThrowsError(try UncheckedAppEmpty.fromCBOR(CBORCodec.encodeProfile(invalid.value)))
    }
}

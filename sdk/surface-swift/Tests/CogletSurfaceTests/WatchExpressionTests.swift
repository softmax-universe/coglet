import Foundation
import XCTest
@testable import CogletSurface

final class WatchExpressionTests: XCTestCase {
    private func data(_ s: String) -> Data { Data(s.utf8) }
    private func evaluate(_ s: String, current: String = "null", previous: String? = nil,
                          operations: Int = WatchExpression.maxOperations,
                          kernels: [String: WatchKernel] = [:]) throws -> WatchExpression.Result {
        try WatchExpression(json: data(s)).evaluate(current: data(current), previous: previous.map(data),
                                                   kernels: kernels, operations: operations)
    }
    private func literal(_ s: String) -> String { #"{"op":"Literal","value":\#(s)}"# }
    private func assertRefusal(_ error: WatchExpressionError, _ body: () throws -> Void,
                               file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try body(), file: file, line: line) {
            XCTAssertEqual($0 as? WatchExpressionError, error, file: file, line: line)
        }
    }

    func testSharedExpressionCorpus() throws {
        // Consume the frozen Rust fixture in place; do not copy or rewrite it.
        let path = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("fast-loop/tests/fixtures/exprs.json")
        struct Case: Decodable {
            let name: String
            let observation: RawJSON
            let expr: RawJSON
            let expected: RawJSON
            let invalid: Bool
        }
        let cases = try JSONDecoder().decode([Case].self, from: Data(contentsOf: path))
        XCTAssertEqual(cases.count, 13)
        for c in cases {
            if c.invalid {
                assertRefusal(.invalid) {
                    _ = try WatchExpression(json: c.expr.bytes).evaluate(current: c.observation.bytes)
                }
            } else {
                let expression = try WatchExpression(json: c.expr.bytes)
                let result = try expression.evaluate(current: c.observation.bytes)
                let expected = try WatchExpression(json: data(#"{"op":"Literal","value":\#(String(decoding: c.expected.bytes, as: UTF8.self))}"#))
                    .evaluate(current: data("null"))
                XCTAssertEqual(result.value, expected.value, c.name)
                let replay = try expression.evaluate(current: c.observation.bytes, operations: result.operations)
                XCTAssertEqual(replay.value, result.value, c.name)
                XCTAssertEqual(replay.operations, result.operations, c.name)
                assertRefusal(.exhausted) {
                    _ = try expression.evaluate(current: c.observation.bytes, operations: result.operations - 1)
                }
            }
        }
    }

    func testMissingKernelRefuses() throws {
        assertRefusal(.missingKernel("distance")) {
            _ = try evaluate(#"{"op":"Call","name":"distance","args":[]}"#)
        }
        let result = try evaluate(#"{"op":"Call","name":"distance","args":[{"op":"Literal","value":3}]}"#,
                                  kernels: ["distance": { args, budget in try budget.charge(2); return args[0] }])
        XCTAssertEqual(result.value, .unsigned(3))
        XCTAssertEqual(result.operations, 14) // call + name + literal/copy + kernel + return copy
    }

    func testChangedWithoutPreviousFalse() throws {
        let expr = #"{"op":"Changed","expr":{"op":"Read","pointer":"/missing"}}"#
        XCTAssertEqual(try evaluate(expr, operations: 1).value, .bool(false))
        assertRefusal(.invalid) { _ = try evaluate(expr, previous: "null") }
        let changed = #"{"op":"Changed","expr":{"op":"Read","pointer":"/n"}}"#
        XCTAssertEqual(try evaluate(changed, current: #"{"n":2}"#, previous: #"{"n":1}"#).value, .bool(true))
        XCTAssertEqual(try evaluate(changed, current: #"{"n":2}"#, previous: #"{"n":2}"#).value, .bool(false))
    }

    func testBudgetAndDepthRefuseWithoutMutation() throws {
        let expression = try WatchExpression(json: data(literal("[1,2,3]")))
        let snapshot = data(#"{"n":[1,2,3]}"#), before = snapshot
        for budget in 0..<5 {
            assertRefusal(.exhausted) { _ = try expression.evaluate(current: snapshot, operations: budget) }
            XCTAssertEqual(snapshot, before)
        }
        XCTAssertEqual(try expression.evaluate(current: snapshot, operations: 5).value,
                       .array([.unsigned(1), .unsigned(2), .unsigned(3)]))
        let deep = String(repeating: "[", count: 65) + "0" + String(repeating: "]", count: 65)
        assertRefusal(.depthLimit) { _ = try expression.evaluate(current: data(deep)) }
        XCTAssertEqual(try expression.evaluate(current: snapshot).operations, 5)
    }

    func testIntegerAndTruthSemantics() throws {
        for n in ["-9223372036854775808", "9223372036854775807", "18446744073709551615"] {
            XCTAssertEqual(String(decoding: try evaluate(literal(n)).json, as: UTF8.self), n)
        }
        for n in ["-9223372036854775809", "18446744073709551616", "1.0", "1e0", "01", "+1"] {
            assertRefusal(.invalid) { _ = try evaluate(literal(n)) }
        }
        assertRefusal(.invalid) { _ = try evaluate(#"{"op":"Not","expr":{"op":"Literal","value":1}}"#) }
        assertRefusal(.invalid) {
            _ = try evaluate(#"{"op":"Lt","left":{"op":"Literal","value":18446744073709551615},"right":{"op":"Literal","value":0}}"#)
        }
        XCTAssertEqual(try evaluate(#"{"op":"Eq","left":{"op":"Literal","value":true},"right":{"op":"Literal","value":1}}"#).value, .bool(false))
        XCTAssertEqual(try evaluate(#"{"op":"All","exprs":[]}"#).value, .bool(true))
        XCTAssertEqual(try evaluate(#"{"op":"Any","exprs":[]}"#).value, .bool(false))
        XCTAssertEqual(try evaluate(#"{"op":"Any","exprs":[{"op":"Literal","value":true},{"op":"Read","pointer":"/missing"}]}"#).value, .bool(true))
    }

    func testExactAndOverInputDepthAndNodes() throws {
        let expression = try WatchExpression(json: data(literal("true")))
        let exact = "null" + String(repeating: " ", count: WatchExpression.maxInputBytes - 4)
        _ = try expression.evaluate(current: data(exact), previous: data(exact))
        assertRefusal(.inputLimit) { _ = try expression.evaluate(current: data(exact + " ")) }
        assertRefusal(.inputLimit) { _ = try expression.evaluate(current: data("null"), previous: data(exact + " ")) }
        let source = literal("true")
        _ = try WatchExpression(json: data(source + String(repeating: " ", count: WatchExpression.maxInputBytes - source.utf8.count)))
        assertRefusal(.inputLimit) {
            _ = try WatchExpression(json: data(source + String(repeating: " ", count: WatchExpression.maxInputBytes - source.utf8.count + 1)))
        }
        let exactDepth = String(repeating: "[", count: 64) + "0" + String(repeating: "]", count: 64)
        _ = try expression.evaluate(current: data(exactDepth))
        assertRefusal(.depthLimit) { _ = try expression.evaluate(current: data("[" + exactDepth + "]")) }
        let exactNodes = "[" + Array(repeating: "0", count: WatchExpression.maxNodes - 1).joined(separator: ",") + "]"
        _ = try expression.evaluate(current: data(exactNodes))
        assertRefusal(.nodeLimit) { _ = try expression.evaluate(current: data("[0," + exactNodes.dropFirst())) }
    }

    func testExactAndOverOutputAndOperations() throws {
        let call = #"{"op":"Call","name":"k","args":[]}"#
        let exact = String(repeating: "a", count: WatchExpression.maxOutputBytes - 2)
        XCTAssertEqual(try evaluate(call, kernels: ["k": { _, _ in .string(exact) }]).json.count,
                       WatchExpression.maxOutputBytes)
        assertRefusal(.outputLimit) {
            _ = try evaluate(call, kernels: ["k": { _, _ in .string(exact + "a") }])
        }
        // Escaping expands bytes; limits count encoded UTF-8, not characters.
        let controls = String(repeating: "\0", count: 11_000)
        assertRefusal(.outputLimit) { _ = try evaluate(call, kernels: ["k": { _, _ in .string(controls) }]) }
        let v = literal("true")
        XCTAssertEqual(try evaluate(v, operations: 2).operations, 2)
        assertRefusal(.exhausted) { _ = try evaluate(v, operations: 1) }
        // Intermediate output limits are checked even when the final answer is tiny.
        let big: WatchValue = .array(Array(repeating: .string(String(repeating: "\0", count: 64)), count: 3000))
        assertRefusal(.exhausted) { _ = try evaluate(call, kernels: ["k": { _, _ in big }]) }
    }

    func testDuplicateASTFieldsRefuseButJSONMapsKeepLast() throws {
        for source in [#"{"op":"Literal","value":1,"value":2}"#,
                       #"{"op":"Literal","op":"Literal","value":2}"#,
                       #"{"op":"Not","expr":{"op":"Literal","value":true,"value":false}}"#] {
            assertRefusal(.invalid) { _ = try evaluate(source) }
        }
        XCTAssertEqual(try evaluate(literal(#"{"n":1,"n":2}"#)).value,
                       .object([WatchField("n", .unsigned(2))]))
        XCTAssertEqual(try evaluate(#"{"op":"Read","pointer":"/n"}"#, current: #"{"n":1,"n":2}"#).value,
                       .unsigned(2))
        let fields = (0..<4000).map { "\"k\($0)\":\($0)" }.joined(separator: ",")
        let object = "{" + fields + "}"
        XCTAssertEqual(try evaluate(#"{"op":"Eq","left":{"op":"Read","pointer":""},"right":{"op":"Read","pointer":""}}"#,
                                    current: object).value, .bool(true))
    }

    func testUnicodePointersAndStrictGrammar() throws {
        let snapshot = #"{"é":1,"e\u0301":2,"a/b":{"~key":[3]},"💡":"雪"}"#
        XCTAssertEqual(try evaluate(#"{"op":"Read","pointer":"/é"}"#, current: snapshot).value, .unsigned(1))
        XCTAssertEqual(try evaluate(#"{"op":"Read","pointer":"/e\u0301"}"#, current: snapshot).value, .unsigned(2))
        XCTAssertEqual(try evaluate(#"{"op":"Read","pointer":"/a~1b/~0key/0"}"#, current: snapshot).value, .unsigned(3))
        let unicode = try evaluate(#"{"op":"Read","pointer":"/💡"}"#, current: snapshot)
        XCTAssertEqual(unicode.value, .string("雪"))
        XCTAssertEqual(unicode.operations, 10) // 1 + 5-byte pointer + 1 + 3-byte string
        XCTAssertEqual(try evaluate(#"{"op":"Eq","left":{"op":"Literal","value":"é"},"right":{"op":"Literal","value":"e\u0301"}}"#).value, .bool(false))
        for source in [#"{"op":"Read","pointer":"/a~1b/~0key/00"}"#,
                       #"{"op":"Literal","value":true,"extra":1}"#,
                       #"{"op":"Act","verb":"x"}"#] {
            assertRefusal(.invalid) { _ = try evaluate(source, current: snapshot) }
        }
    }
}

// Preserve integer lexemes while decoding the fixture container. JSONDecoder's
// Int64/UInt64 decoding is exact; never pass the corpus through Double/NSNumber.
private struct RawJSON: Decodable {
    let bytes: Data
    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        let s: String
        if c.decodeNil() { s = "null" }
        else if let b = try? c.decode(Bool.self) { s = b ? "true" : "false" }
        else if let n = try? c.decode(Int64.self) { s = String(n) }
        else if let n = try? c.decode(UInt64.self) { s = String(n) }
        // Only the invalid floating-point fixture reaches this branch. Preserve
        // its noninteger spelling so the production parser must refuse it.
        else if let n = try? c.decode(Double.self) { s = String(n) }
        else if let v = try? c.decode(String.self) { s = String(decoding: try JSONEncoder().encode(v), as: UTF8.self) }
        else if let a = try? c.decode([RawJSON].self) {
            s = "[" + a.map { String(decoding: $0.bytes, as: UTF8.self) }.joined(separator: ",") + "]"
        } else {
            let o = try c.decode([String: RawJSON].self)
            s = try "{" + o.sorted(by: { $0.key < $1.key }).map { key, value in
                String(decoding: try JSONEncoder().encode(key), as: UTF8.self) + ":" + String(decoding: value.bytes, as: UTF8.self)
            }.joined(separator: ",") + "}"
        }
        bytes = Data(s.utf8)
    }
}

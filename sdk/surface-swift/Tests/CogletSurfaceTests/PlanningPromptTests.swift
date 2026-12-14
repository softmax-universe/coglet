import XCTest
@testable import CogletSurface

/// Literal expected strings shared with planning_prompt_test.go.
private let expectedSystemWalkLook =
    "{\"identity\":\"planner é\",\"instructions\":\"Use the kit. Return only the fixed reply schema.\",\"kit\":[\"walk\",\"look\"],\"reply_schema\":{\"required\":[\"steps\"],\"type\":\"object\"}}"
private let expectedUserTick1 =
    "{\"observations\":{\"tick\":1},\"events\":[1],\"goals\":[\"goal 1\"],\"program\":{\"cursor\":1}}"
private let expectedUserTick2 =
    "{\"observations\":{\"tick\":2},\"events\":[2],\"goals\":[\"goal 2\"],\"program\":{\"cursor\":2}}"
private let expectedSystemEscaped =
    "{\"identity\":\"planner é\",\"instructions\":\"Say \\\"hi\\\".\\nThen plan.\",\"kit\":[\"walk\",\"look\"],\"reply_schema\":{\"nested\":{\"a\":\"café\",\"z\":\"line\\nnext\",\"é\":\"ok\"},\"quote\":\"say \\\"hi\\\"\",\"type\":\"object\"}}"

final class PlanningPromptTests: XCTestCase {
    private func walkLookPrompt(_ n: Int64) -> PlanningPrompt {
        PlanningPrompt(
            identity: "planner é",
            instructions: "Use the kit. Return only the fixed reply schema.",
            kit: ["walk", "look"],
            replySchema: .object([
                ("type", .string("object")),
                ("required", .array([.string("steps")])),
            ]),
            observations: .object([("tick", .integer(n))]),
            events: .array([.integer(n)]),
            goals: .array([.string("goal \(n)")]),
            program: .object([("cursor", .integer(n))])
        )
    }

    private func assertBytes(_ got: String, _ want: String, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(Array(got.utf8), Array(want.utf8), "got \(got)\nwant \(want)", file: file, line: line)
    }

    func testVolatileTailPreservesExactSystemBytes() {
        let a = walkLookPrompt(1).build()
        let b = walkLookPrompt(2).build()
        assertBytes(a.system, b.system)
        assertBytes(a.system, expectedSystemWalkLook)
        assertBytes(a.user, expectedUserTick1)
        assertBytes(b.user, expectedUserTick2)
        XCTAssertNotEqual(Array(a.user.utf8), Array(b.user.utf8))
    }

    func testKitOrderAndSchemaChangesAlterSystem() {
        let walkLook = walkLookPrompt(1).build()
        var lookWalk = walkLookPrompt(1)
        lookWalk.kit = ["look", "walk"]
        let lookSys = lookWalk.build().system
        XCTAssertNotEqual(Array(walkLook.system.utf8), Array(lookSys.utf8))
        XCTAssertNotEqual(Array(lookSys.utf8), Array(expectedSystemWalkLook.utf8))
        var schema = walkLookPrompt(1)
        schema.replySchema = .object([
            ("type", .string("object")),
            ("required", .array([.string("acts")])),
        ])
        let changed = schema.build()
        XCTAssertNotEqual(Array(changed.system.utf8), Array(walkLook.system.utf8))
        assertBytes(changed.user, walkLook.user)
    }

    func testUTF8EscapingAndNestedSchemaHaveDeterministicBytes() {
        let p = PlanningPrompt(
            identity: "planner é",
            instructions: "Say \"hi\".\nThen plan.",
            kit: ["walk", "look"],
            replySchema: .object([
                ("type", .string("object")),
                ("nested", .object([
                    ("z", .string("line\nnext")),
                    ("a", .string("café")),
                    ("é", .string("ok")),
                ])),
                ("quote", .string("say \"hi\"")),
            ]),
            observations: .object([("tick", .integer(1))]),
            events: .array([.integer(1)]),
            goals: .array([.string("goal 1")]),
            program: .object([("cursor", .integer(1))])
        )
        let built = p.build()
        assertBytes(built.system, expectedSystemEscaped)
        assertBytes(built.user, expectedUserTick1)
        assertBytes(p.build().system, built.system)
    }

    func testBuilderReturnsExactlySystemAndUserStrings() {
        let input = walkLookPrompt(1).gatewayInput()
        XCTAssertEqual(input.count, 2)
        XCTAssertEqual(Set(input.keys), Set(["system", "user"]))
        assertBytes(input["system"]!, expectedSystemWalkLook)
        assertBytes(input["user"]!, expectedUserTick1)
    }
}

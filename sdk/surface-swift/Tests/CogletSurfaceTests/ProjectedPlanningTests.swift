import Foundation
import XCTest
import CogletSurface

final class ProjectedPlanningTests: XCTestCase {
    private let revision: UInt64 = 7
    private func prompt(_ tick: Int64 = 1) -> PlanningPrompt {
        PlanningPrompt(identity: "planner", instructions: "Use the kit.", kit: ["look", "walk"],
            replySchema: .object([("type", .string("object"))]),
            observations: .object([("tick", .integer(tick))]), events: .array([]),
            goals: .array([.string("explore")]), program: .null)
    }
    private func catalog(_ schema: String = " {\"type\":\"object\"} \n") throws -> ToolCatalogProjector {
        try ToolCatalogProjector(revision: revision, tools: [
            ToolCatalogSchema(id: "look", schemaBytes: Array(schema.utf8),
                suppliedSchemaTokens: 12, suppliedNameTokens: 2),
            ToolCatalogSchema(id: "walk", schemaBytes: Array("opaque walk".utf8),
                suppliedSchemaTokens: 10, suppliedNameTokens: 1)
        ], tokenCountBasis: "test-basis")
    }
    private func window() throws -> ToolCatalogWindow { try ToolCatalogWindow(start: 0, end: 10) }
    private func history(complete: Bool = true, revision: UInt64 = 7,
                         events: [ToolCatalogInvocation] = []) throws -> ToolCatalogHistory {
        ToolCatalogHistory(revision: revision, coverage: try window(), complete: complete, invocations: events)
    }
    private func build(_ assembler: ProjectedPlanning, history: ToolCatalogHistory? = nil,
                       expansionIDs: [String] = []) throws -> ProjectedPlanningRequest {
        try assembler.build(revision: revision, logicalTime: 10, window: window(),
                            history: history, expansionIDs: expansionIDs)
    }
    private func entries(_ request: ProjectedPlanningRequest) throws -> [[String: Any]] {
        let user = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(request.user.utf8)) as? [String: Any])
        let observations = try XCTUnwrap(user["observations"] as? [String: Any])
        return try XCTUnwrap(observations["catalog"] as? [[String: Any]])
    }
    private func assertBytes(_ a: String, _ b: String, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(Array(a.utf8), Array(b.utf8), file: file, line: line)
    }

    func testProjectedPlanningStableSystem() throws {
        var input = prompt()
        let snapshot = input.build()
        let tools = try catalog()
        let originalTools = tools.tools
        let assembler = try ProjectedPlanning(prompt: input, catalog: tools)
        input.identity = "caller edited after snapshot"
        input.observations = .null
        let deferred = try build(assembler, history: history())
        let used = try build(assembler, history: history(events: [
            ToolCatalogInvocation(id: "call1", toolID: "look", time: 9)
        ]))
        let tick2 = try build(ProjectedPlanning(prompt: prompt(2), catalog: tools), history: history())
        for request in [deferred, used, tick2] { assertBytes(request.system, snapshot.system) }
        XCTAssertNotEqual(Array(deferred.user.utf8), Array(used.user.utf8))
        XCTAssertNotEqual(Array(deferred.user.utf8), Array(tick2.user.utf8))
        XCTAssertEqual(tools.tools, originalTools)
        XCTAssertEqual(try entries(deferred).map { $0["presentation"] as? String }, ["names_only", "names_only"])
        XCTAssertEqual(deferred.projection.accounting.suppliedPresentedTokens, 3)
        XCTAssertEqual(used.projection.accounting.suppliedPresentedTokens, 13)
        XCTAssertNil(used.projection.accounting.measuredProviderSavings)
        assertBytes(try build(assembler, history: history()).user, deferred.user)
        assertBytes(prompt().build().user, snapshot.user)
    }

    func testProjectedPlanningIncompleteHistory() throws {
        let assembler = try ProjectedPlanning(prompt: prompt(), catalog: catalog())
        let short = ToolCatalogHistory(revision: revision,
            coverage: try ToolCatalogWindow(start: 1, end: 10), complete: true, invocations: [])
        for history in [nil, try history(complete: false), short] {
            let request = try build(assembler, history: history)
            XCTAssertFalse(request.projection.historyEligible)
            XCTAssertEqual(try entries(request).map { $0["presentation"] as? String }, ["full_schema", "full_schema"])
            XCTAssertTrue(request.projection.entries.allSatisfy { $0.invocationCount == nil })
            XCTAssertEqual(request.projection.accounting.suppliedPresentedTokens, 22)
        }
    }

    func testProjectedPlanningPinnedExpansion() throws {
        let raw = " {\"description\":\"cafe\u{301}\",\"quote\":\"\\\"\"} \n"
        let assembler = try ProjectedPlanning(prompt: prompt(), catalog: catalog(raw))
        let request = try build(assembler, history: history(), expansionIDs: ["walk", "look"])
        let decoded = try entries(request)
        XCTAssertEqual(decoded.map { $0["id"] as? String }, ["look", "walk"])
        assertBytes(try XCTUnwrap(decoded[0]["schema"] as? String), raw)
        XCTAssertEqual(request.projection.entries[0].presentation, .fullSchema(Array(raw.utf8)))
        // Swift's default String equality would hide this replacement.
        let composed = raw.replacingOccurrences(of: "e\u{301}", with: "é")
        XCTAssertEqual(raw, composed)
        XCTAssertNotEqual(Array(raw.utf8), Array(composed.utf8))
        let other = try build(ProjectedPlanning(prompt: prompt(), catalog: catalog(composed)),
                              history: history(), expansionIDs: ["look", "walk"])
        XCTAssertNotEqual(request, other)
        XCTAssertEqual(try build(assembler, history: history()).projection.entries[0].presentation, .namesOnly)
        XCTAssertEqual(request.projection.accounting.suppliedPresentedTokens, 22)
        let invalid = try ToolCatalogProjector(revision: 7,
            tools: [ToolCatalogSchema(id: "bad", schemaBytes: [0xff])])
        XCTAssertThrowsError(try ProjectedPlanning(prompt: prompt(), catalog: invalid)) {
            XCTAssertEqual($0 as? ProjectedPlanningError, .invalidSchemaUTF8("bad"))
        }
    }

    func testProjectedPlanningAtomicRefusal() throws {
        let source = prompt()
        let assembler = try ProjectedPlanning(prompt: source, catalog: catalog())
        let goodHistory = try history()
        let good = try build(assembler, history: goodHistory)
        var published: ProjectedPlanningRequest? = good
        func refuses(_ operation: () throws -> ProjectedPlanningRequest) {
            XCTAssertThrowsError(try { published = try operation() }())
            XCTAssertEqual(published, good)
            XCTAssertEqual(try build(assembler, history: goodHistory), good)
        }
        refuses { try assembler.build(revision: 8, logicalTime: 10, window: window(), history: goodHistory) }
        refuses { try build(assembler, history: history(revision: 8)) }
        refuses { try build(assembler, history: goodHistory, expansionIDs: ["look", "absent"]) }
        refuses { try build(assembler, history: goodHistory, expansionIDs: ["look", "look"]) }
        for time: Int64 in [-1, 9, ToolCatalogWindow.maximumTime + 1, Int64.max] {
            refuses { try assembler.build(revision: 7, logicalTime: time, window: window(), history: goodHistory) }
        }
        let future = ToolCatalogHistory(revision: 7,
            coverage: try ToolCatalogWindow(start: 0, end: 11), complete: false, invocations: [])
        refuses { try build(assembler, history: future) }
        refuses { try build(assembler, history: history(complete: false, events: [
            ToolCatalogInvocation(id: "b", toolID: "look", time: 8),
            ToolCatalogInvocation(id: "a", toolID: "walk", time: 7)
        ])) }
        refuses { try build(assembler, history: history(events: [
            ToolCatalogInvocation(id: "a", toolID: "look", time: -1)
        ])) }
        let byteCount = good.system.utf8.count + good.user.utf8.count
        XCTAssertEqual(try build(ProjectedPlanning(prompt: source, catalog: catalog(),
            outputByteLimit: byteCount), history: goodHistory), good)
        refuses { try build(ProjectedPlanning(prompt: source, catalog: catalog(),
            outputByteLimit: byteCount - 1), history: goodHistory) }
        // Expansion is charged after escaping, not by supplied token estimates.
        refuses { try build(ProjectedPlanning(prompt: source, catalog: catalog(),
            outputByteLimit: byteCount), history: goodHistory, expansionIDs: ["look"]) }
        for limit in [0, -1, ProjectedPlanning.maximumOutputBytes + 1, Int.max] {
            XCTAssertThrowsError(try ProjectedPlanning(prompt: source, catalog: catalog(), outputByteLimit: limit))
        }
        assertBytes(source.build().system, prompt().build().system)
        assertBytes(source.build().user, prompt().build().user)
    }

    func testProjectedPlanningExactGatewayShape() throws {
        let request = try build(ProjectedPlanning(prompt: prompt(), catalog: catalog()), history: history())
        assertBytes(request.system,
            "{\"identity\":\"planner\",\"instructions\":\"Use the kit.\",\"kit\":[\"look\",\"walk\"],\"reply_schema\":{\"type\":\"object\"}}")
        assertBytes(request.user,
            "{\"observations\":{\"catalog\":[{\"id\":\"look\",\"presentation\":\"names_only\"},{\"id\":\"walk\",\"presentation\":\"names_only\"}],\"observations\":{\"tick\":1}},\"events\":[],\"goals\":[\"explore\"],\"program\":null}")
        let gateway = request.gatewayInput()
        XCTAssertEqual(Set(gateway.keys), Set(["system", "user"]))
        XCTAssertEqual(gateway.count, 2)
        assertBytes(try XCTUnwrap(gateway["system"]), request.system)
        assertBytes(try XCTUnwrap(gateway["user"]), request.user)
        XCTAssertEqual(request.projection.revision, 7)
        XCTAssertTrue(request.projection.historyEligible)
        XCTAssertFalse(request.user.contains("caller_supplied_token_counts"))
        // Runnable documentation example: builds two requests, no provider calls.
        let schema = ToolCatalogSchema(id: "look", schemaBytes: Array("{\"type\":\"object\"}".utf8))
        let catalog = try ToolCatalogProjector(revision: 1, tools: [schema])
        let assembly = try ProjectedPlanning(prompt: prompt(), catalog: catalog)
        let window = try ToolCatalogWindow(start: 0, end: 10)
        let history = ToolCatalogHistory(revision: 1, coverage: window, complete: true, invocations: [])
        let first = try assembly.build(revision: 1, logicalTime: 10, window: window, history: history)
        let expanded = try assembly.build(revision: 1, logicalTime: 10, window: window,
                                          history: history, expansionIDs: ["look"])
        assertBytes(first.system, expanded.system)
        XCTAssertEqual(try entries(expanded)[0]["schema"] as? String, "{\"type\":\"object\"}")
    }
}

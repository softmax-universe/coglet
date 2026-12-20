import XCTest
import CogletSurface

final class ToolCatalogProjectionTests: XCTestCase {
    private let search = Array("search-schema".utf8)
    private let read = Array("read-schema".utf8)
    private let write = Array("write-schema-bytes".utf8)

    private func window(_ start: Int64 = 10, _ end: Int64 = 20) throws -> ToolCatalogWindow {
        try ToolCatalogWindow(start: start, end: end)
    }

    private func tool(_ id: String, _ bytes: [UInt8], schema: Int? = 10, name: Int? = 1) -> ToolCatalogSchema {
        ToolCatalogSchema(id: id, schemaBytes: bytes, suppliedSchemaTokens: schema, suppliedNameTokens: name)
    }

    private func projector() throws -> ToolCatalogProjector {
        try ToolCatalogProjector(revision: 7, tools: [
            tool("search:v1", search, schema: 120, name: 4),
            tool("read:v1", read, schema: 80, name: 3),
            tool("write:v1", write, schema: 90, name: 5),
        ], tokenCountBasis: "tokenizer:v1")
    }

    private func history(complete: Bool = true, start: Int64 = 0, end: Int64 = 100,
                         events: [ToolCatalogInvocation]) throws -> ToolCatalogHistory {
        ToolCatalogHistory(revision: 7, coverage: try ToolCatalogWindow(start: start, end: end),
                           complete: complete, invocations: events)
    }

    private func call(_ tool: String, id: String, time: Int64) -> ToolCatalogInvocation {
        ToolCatalogInvocation(id: id, toolID: tool, time: time)
    }

    private func assertKinds(_ projection: ToolCatalogProjection, _ expected: [(String, Bool)],
                             file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(projection.entries.map(\.id), expected.map(\.0), file: file, line: line)
        let deferred = projection.entries.map { entry in
            switch entry.presentation {
            case .fullSchema: return false
            case .namesOnly: return true
            }
        }
        XCTAssertEqual(deferred, expected.map(\.1), file: file, line: line)
    }

    func testUnusedDefersOnlyWithCompleteEligibleHistory() throws {
        let catalog = try projector()
        let covered = try catalog.project(revision: 7, window: window(),
            history: history(events: [call("search:v1", id: "c1", time: 12)]))
        XCTAssertTrue(covered.historyEligible)
        assertKinds(covered, [("search:v1", false), ("read:v1", true), ("write:v1", true)])
        XCTAssertEqual(covered.entries.map(\.invocationCount), [1, 0, 0] as [Int?])

        let incomplete = try catalog.project(revision: 7, window: window(),
            history: history(complete: false, events: [call("search:v1", id: "c1", time: 12)]))
        XCTAssertFalse(incomplete.historyEligible)
        assertKinds(incomplete, [("search:v1", false), ("read:v1", false), ("write:v1", false)])
        XCTAssertEqual(incomplete.entries.map(\.invocationCount), [nil, nil, nil] as [Int?])

        let narrowCoverage = try catalog.project(revision: 7, window: window(),
            history: history(start: 10, end: 15, events: [call("search:v1", id: "c1", time: 12)]))
        XCTAssertFalse(narrowCoverage.historyEligible)
        assertKinds(narrowCoverage, [("search:v1", false), ("read:v1", false), ("write:v1", false)])

        let missing = try catalog.project(revision: 7, window: window(), history: nil)
        XCTAssertFalse(missing.historyEligible)
        assertKinds(missing, [("search:v1", false), ("read:v1", false), ("write:v1", false)])

        let emptyComplete = try catalog.project(revision: 7, window: window(), history: history(events: []))
        XCTAssertTrue(emptyComplete.historyEligible)
        assertKinds(emptyComplete, [("search:v1", true), ("read:v1", true), ("write:v1", true)])
    }

    func testInvokedAndRequestedStayFull() throws {
        let catalog = try projector()
        let projection = try catalog.project(revision: 7, window: window(),
            history: history(events: [
                call("search:v1", id: "c1", time: 10),
                call("search:v1", id: "c2", time: 19),
            ]), requestedIDs: ["write:v1"])
        assertKinds(projection, [("search:v1", false), ("read:v1", true), ("write:v1", false)])
        XCTAssertEqual(projection.entries.map(\.invocationCount), [2, 0, 0] as [Int?])
        if case .fullSchema(let bytes) = projection.entries[0].presentation {
            XCTAssertEqual(bytes, search)
        } else { return XCTFail("invoked schema") }
        if case .fullSchema(let bytes) = projection.entries[2].presentation {
            XCTAssertEqual(bytes, write)
        } else { return XCTFail("requested schema") }
        let stale = try catalog.project(revision: 7, window: window(),
            history: history(events: [call("search:v1", id: "old", time: 0),
                                      call("read:v1", id: "in", time: 15)]))
        assertKinds(stale, [("search:v1", true), ("read:v1", false), ("write:v1", true)])
    }

    func testExactExpansionBytesAndTwoStepPromptAssembly() throws {
        let catalog = try projector()
        let projection = try catalog.project(revision: 7, window: window(),
            history: history(events: [call("search:v1", id: "c1", time: 12)]),
            requestedIDs: ["write:v1"])
        var prompt: [(String, [UInt8]?)] = []
        for entry in projection.entries {
            switch entry.presentation {
            case .fullSchema(let bytes): prompt.append((entry.id, bytes))
            case .namesOnly: prompt.append((entry.id, nil))
            }
        }
        XCTAssertEqual(prompt.map(\.0), ["search:v1", "read:v1", "write:v1"])
        XCTAssertEqual(prompt[0].1, search)
        XCTAssertNil(prompt[1].1)
        XCTAssertEqual(prompt[2].1, write)

        let expanded = try catalog.expand(revision: 7, requestedIDs: ["read:v1", "write:v1"])
        XCTAssertEqual(expanded.map(\.id), ["read:v1", "write:v1"])
        XCTAssertEqual(expanded[0].schemaBytes, read)
        XCTAssertEqual(expanded[1].schemaBytes, write)
        // The caller, not the projector, assembles the second prompt catalog.
        let expansions = Dictionary(uniqueKeysWithValues: expanded.map { ($0.id, $0.schemaBytes) })
        let secondPrompt = prompt.map { (id, bytes) in (id, expansions[id] ?? bytes) }
        XCTAssertEqual(secondPrompt.map(\.0), ["search:v1", "read:v1", "write:v1"])
        XCTAssertEqual(secondPrompt[0].1, prompt[0].1)
        XCTAssertEqual(secondPrompt[1].1, read)
        XCTAssertEqual(secondPrompt[2].1, prompt[2].1)
        XCTAssertEqual(try catalog.expand(revision: 7, requestedIDs: []).map(\.id), [])
        var mutated = write
        mutated[0] = 0x20
        XCTAssertEqual(expanded[1].schemaBytes, Array("write-schema-bytes".utf8))
    }

    func testUnknownRevisionDuplicatesTimeRegressionAndExhaustionRejectAtomically() throws {
        let catalog = try projector()
        let goodWindow = try window()
        let goodHistory = try history(events: [call("search:v1", id: "c1", time: 12)])

        XCTAssertThrowsError(try catalog.project(revision: 7, window: goodWindow,
            history: goodHistory, requestedIDs: ["nope"])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .unknownID("nope"))
        }
        XCTAssertThrowsError(try catalog.project(revision: 7, window: goodWindow,
            history: history(events: [call("missing:v1", id: "c1", time: 12)]))) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .unknownID("missing:v1"))
        }
        XCTAssertThrowsError(try catalog.expand(revision: 7, requestedIDs: ["ghost"])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .unknownID("ghost"))
        }
        XCTAssertThrowsError(try catalog.project(revision: 8, window: goodWindow, history: goodHistory)) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .revisionMismatch)
        }
        XCTAssertThrowsError(try catalog.project(revision: 7, window: goodWindow,
            history: history(events: [call("search:v1", id: "c1", time: 12)]).withRevision(8))) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .revisionMismatch)
        }
        XCTAssertThrowsError(try catalog.expand(revision: 6, requestedIDs: ["read:v1"])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .revisionMismatch)
        }
        XCTAssertThrowsError(try catalog.project(revision: 7, window: goodWindow,
            history: goodHistory, requestedIDs: ["read:v1", "read:v1"])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .duplicateID("read:v1"))
        }
        XCTAssertThrowsError(try catalog.project(revision: 7, window: goodWindow,
            history: history(events: [call("search:v1", id: "dup", time: 10),
                                      call("read:v1", id: "dup", time: 11)]))) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .duplicateID("dup"))
        }
        XCTAssertThrowsError(try ToolCatalogProjector(revision: 1, tools: [
            tool("same", search), tool("same", read),
        ], tokenCountBasis: "t")) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .duplicateID("same"))
        }
        XCTAssertThrowsError(try catalog.expand(revision: 7, requestedIDs: ["read:v1", "read:v1"])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .duplicateID("read:v1"))
        }
        XCTAssertThrowsError(try catalog.project(revision: 7, window: goodWindow,
            history: history(events: [call("search:v1", id: "a", time: 12),
                                      call("read:v1", id: "b", time: 11)]))) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .timeRegression)
        }
        XCTAssertNoThrow(try catalog.project(revision: 7, window: goodWindow,
            history: history(events: [call("search:v1", id: "a", time: 12),
                                      call("read:v1", id: "b", time: 12)])))
        XCTAssertThrowsError(try catalog.project(revision: 7, window: goodWindow,
            history: history(events: [call("search:v1", id: "a", time: 100)]))) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .eventOutsideHistory)
        }

        XCTAssertThrowsError(try ToolCatalogProjector(revision: 1, tools: (0...128).map {
            tool("t\($0)", search)
        })) { XCTAssertEqual($0 as? ToolCatalogProjectionError, .resourceExhausted) }
        XCTAssertEqual(try ToolCatalogProjector(revision: 1, tools: (0..<128).map {
            tool("t\($0)", [0x61])
        }, tokenCountBasis: "t").tools.count, 128)
        XCTAssertThrowsError(try ToolCatalogProjector(revision: 1, tools: [
            tool("x", Array(repeating: 1, count: 65_537)),
        ])) { XCTAssertEqual($0 as? ToolCatalogProjectionError, .resourceExhausted) }
        XCTAssertThrowsError(try ToolCatalogProjector(revision: 1, tools: [tool("x", [])])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .resourceExhausted)
        }
        let events = (0..<4_097).map { call("search:v1", id: "i\($0)", time: Int64($0 % 90)) }
        XCTAssertThrowsError(try catalog.project(revision: 7, window: goodWindow,
            history: history(events: events))) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .resourceExhausted)
        }
        XCTAssertThrowsError(try catalog.project(revision: 7, window: goodWindow, history: nil,
            requestedIDs: (0..<129).map { "search:v1" + String($0) })) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .resourceExhausted)
        }
        XCTAssertThrowsError(try ToolCatalogWindow(start: 5, end: 5)) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .invalidWindow)
        }
        XCTAssertThrowsError(try ToolCatalogWindow(start: -1, end: 2)) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .invalidWindow)
        }
        XCTAssertThrowsError(try ToolCatalogProjector(revision: 1, tools: [tool("é", search)])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .invalidIdentity)
        }
        XCTAssertThrowsError(try ToolCatalogProjector(revision: 1, tools: [tool("", search)])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .invalidIdentity)
        }
        XCTAssertThrowsError(try ToolCatalogProjector(revision: 1, tools: [
            tool(String(repeating: "a", count: 129), search),
        ])) { XCTAssertEqual($0 as? ToolCatalogProjectionError, .invalidIdentity) }
        XCTAssertThrowsError(try ToolCatalogProjector(revision: 1, tools: [
            tool("ok", search, schema: -1),
        ])) { XCTAssertEqual($0 as? ToolCatalogProjectionError, .invalidCount) }
        XCTAssertThrowsError(try ToolCatalogProjector(revision: 1, tools: [
            tool("ok", search, schema: 10),
        ])) { XCTAssertEqual($0 as? ToolCatalogProjectionError, .invalidCount) }
        XCTAssertThrowsError(try ToolCatalogProjector(revision: 1, tools: [
            tool("ok", search, schema: 1_000_000_001),
        ], tokenCountBasis: "t")) { XCTAssertEqual($0 as? ToolCatalogProjectionError, .invalidCount) }
    }

    func testReplayIsDeterministicAndPreservesCatalogOrder() throws {
        let catalog = try projector()
        let history = try history(events: [
            call("write:v1", id: "later", time: 18),
            call("search:v1", id: "earlier", time: 18),
        ])
        let first = try catalog.project(revision: 7, window: window(), history: history,
                                        requestedIDs: ["read:v1"])
        let second = try catalog.project(revision: 7, window: window(), history: history,
                                         requestedIDs: ["read:v1"])
        XCTAssertEqual(first, second)
        XCTAssertEqual(first.entries.map(\.id), ["search:v1", "read:v1", "write:v1"])
        XCTAssertEqual(try catalog.expand(revision: 7, requestedIDs: ["write:v1", "search:v1"]).map(\.id),
                       ["search:v1", "write:v1"])
        var bytes = search
        bytes[0] = 0x20
        let independent = try projector()
        let again = try independent.project(revision: 7, window: window(), history: history)
        if case .fullSchema(let stored) = again.entries[0].presentation {
            XCTAssertEqual(stored, Array("search-schema".utf8))
        } else { XCTFail("expected full schema") }
    }

    func testUnknownAccountingStaysUnknownAndSavingsStayUnknown() throws {
        let known = try projector()
        let deferred = try known.project(revision: 7, window: window(),
            history: history(events: [call("search:v1", id: "c1", time: 12)]))
        XCTAssertEqual(deferred.accounting.tokenCountBasis, "tokenizer:v1")
        XCTAssertEqual(deferred.accounting.accountingBasis, "caller_supplied_token_counts")
        XCTAssertNil(deferred.accounting.measuredProviderSavings)
        XCTAssertEqual(deferred.accounting.suppliedFullSchemaTokens, 290)
        XCTAssertEqual(deferred.accounting.suppliedPresentedTokens, 120 + 3 + 5)
        XCTAssertEqual(deferred.entries.map(\.suppliedPresentedTokens), [120, 3, 5])

        let partial = try ToolCatalogProjector(revision: 1, tools: [
            ToolCatalogSchema(id: "a", schemaBytes: search, suppliedSchemaTokens: 10, suppliedNameTokens: 1),
            ToolCatalogSchema(id: "b", schemaBytes: read),
        ], tokenCountBasis: "tokenizer:v1")
        let unknown = try partial.project(revision: 1, window: window(),
            history: ToolCatalogHistory(revision: 1, coverage: try ToolCatalogWindow(start: 0, end: 100),
                                        complete: true, invocations: []))
        XCTAssertNil(unknown.accounting.suppliedFullSchemaTokens)
        XCTAssertNil(unknown.accounting.suppliedPresentedTokens)
        XCTAssertNil(unknown.accounting.measuredProviderSavings)
        XCTAssertEqual(unknown.entries.map(\.suppliedPresentedTokens), [1, nil])

        let empty = try ToolCatalogProjector(revision: 3, tools: [], tokenCountBasis: "tokenizer:v1")
        let emptyProjection = try empty.project(revision: 3, window: window(), history: nil)
        XCTAssertEqual(emptyProjection.accounting.suppliedFullSchemaTokens, 0)
        XCTAssertEqual(emptyProjection.accounting.suppliedPresentedTokens, 0)
        XCTAssertNil(emptyProjection.accounting.measuredProviderSavings)
        XCTAssertEqual(emptyProjection.entries, [])
    }

    func testOptInDoesNotMutateInputsOrInventAuthority() throws {
        let original = [tool("search:v1", search, schema: 120, name: 4)]
        let catalog = try ToolCatalogProjector(revision: 1, tools: original, tokenCountBasis: "t")
        _ = try catalog.project(revision: 1, window: window(),
            history: ToolCatalogHistory(revision: 1, coverage: try ToolCatalogWindow(start: 0, end: 30),
                                        complete: true, invocations: []))
        XCTAssertEqual(original[0].id, "search:v1")
        XCTAssertEqual(original[0].schemaBytes, search)
        let expanded = try catalog.expand(revision: 1, requestedIDs: ["search:v1"])
        XCTAssertEqual(expanded[0].schemaBytes, search)
        XCTAssertEqual(catalog.tools[0].schemaBytes, search)
    }
}

private extension ToolCatalogHistory {
    func withRevision(_ revision: UInt64) -> ToolCatalogHistory {
        ToolCatalogHistory(revision: revision, coverage: coverage, complete: complete, invocations: invocations)
    }
}

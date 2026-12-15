import XCTest
@testable import CogletSurface

final class ToolDeferralTests: XCTestCase {
    private let search = Array("search-schema".utf8)
    private let read = Array("read-schema".utf8)
    private let write = Array("write-schema-bytes".utf8)

    private func window(_ start: Int64 = 10, _ end: Int64 = 20) throws -> ToolCatalogWindow {
        try ToolCatalogWindow(start: start, end: end)
    }

    private func tool(_ id: String, _ bytes: [UInt8], schema: Int? = 10, name: Int? = 1) -> ToolCatalogSchema {
        ToolCatalogSchema(id: id, schemaBytes: bytes, suppliedSchemaTokens: schema, suppliedNameTokens: name)
    }

    private func catalog() throws -> ToolCatalogProjector {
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

    private func fingerprint(_ catalog: ToolCatalogProjector) -> [ToolCatalogSchema] {
        catalog.tools
    }

    private func kinds(_ result: ToolDeferral.Result) -> [String] {
        zip(result.projection.entries, result.ledger.tools).map { entry, row in
            let deferred: Bool
            switch entry.presentation {
            case .namesOnly: deferred = true
            case .fullSchema: deferred = false
            }
            XCTAssertEqual(row.deferred, deferred)
            XCTAssertEqual(row.toolID, entry.id)
            return entry.id + (deferred ? ":stub" : ":full")
        }
    }

    func testUnusedToolBecomesDeferredStub() throws {
        let catalog = try catalog()
        let result = try ToolDeferral.project(catalog: catalog, revision: 7, window: window(),
            history: history(events: [call("search:v1", id: "c1", time: 12)]))
        XCTAssertTrue(result.projection.historyEligible)
        XCTAssertEqual(kinds(result), ["search:v1:full", "read:v1:stub", "write:v1:stub"])
        XCTAssertEqual(result.ledger.tools.map(\.invocationCount), [1, 0, 0] as [Int?])
        XCTAssertEqual(result.ledger.tools.map(\.suppliedTokenOverheadSaved), [0, 77, 85] as [Int?])
        XCTAssertEqual(result.ledger.suppliedTokenOverheadSaved, 162)
        XCTAssertEqual(result.ledger.accountingBasis, "caller_supplied_token_counts")
        XCTAssertNil(result.ledger.measuredProviderSavings)
        XCTAssertEqual(result.ledger.tokenCountBasis, "tokenizer:v1")
        XCTAssertEqual(result.ledger.windowStartInclusive, 10)
        XCTAssertEqual(result.ledger.windowEndExclusive, 20)
        if case .fullSchema(let bytes) = result.projection.entries[0].presentation {
            XCTAssertEqual(bytes, search)
        } else { return XCTFail("used schema") }
        if case .namesOnly = result.projection.entries[1].presentation {} else { return XCTFail("unused stub") }
    }

    func testRequestedToolLoadsOriginalBytes() throws {
        let catalog = try catalog()
        let deferred = try ToolDeferral.project(catalog: catalog, revision: 7, window: window(),
            history: history(events: [
                call("search:v1", id: "c1", time: 10),
                call("search:v1", id: "c2", time: 19),
            ]), requestedIDs: ["write:v1"])
        XCTAssertEqual(kinds(deferred), ["search:v1:full", "read:v1:stub", "write:v1:full"])
        XCTAssertEqual(deferred.ledger.tools.map(\.invocationCount), [2, 0, 0] as [Int?])
        XCTAssertEqual(deferred.ledger.tools.map(\.suppliedTokenOverheadSaved), [0, 77, 0] as [Int?])
        XCTAssertEqual(deferred.ledger.suppliedTokenOverheadSaved, 77)
        if case .fullSchema(let bytes) = deferred.projection.entries[2].presentation {
            XCTAssertEqual(bytes, write)
        } else { return XCTFail("requested schema") }

        let loaded = try ToolDeferral.load(catalog: catalog, revision: 7, requestedIDs: ["read:v1", "write:v1"])
        XCTAssertEqual(loaded.map(\.id), ["read:v1", "write:v1"])
        XCTAssertEqual(loaded[0].schemaBytes, read)
        XCTAssertEqual(loaded[1].schemaBytes, write)
        XCTAssertEqual(try ToolDeferral.load(catalog: catalog, revision: 7, requestedIDs: []).map(\.id), [])
        XCTAssertThrowsError(try ToolDeferral.load(catalog: catalog, revision: 7, requestedIDs: ["ghost"])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .unknownID("ghost"))
        }
        XCTAssertThrowsError(try ToolDeferral.load(catalog: catalog, revision: 7, requestedIDs: ["read:v1", "read:v1"])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .duplicateID("read:v1"))
        }
        XCTAssertThrowsError(try ToolDeferral.load(catalog: catalog, revision: 8, requestedIDs: ["read:v1"])) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .revisionMismatch)
        }
    }

    func testReplayLeavesCatalogStateUnchanged() throws {
        let catalog = try catalog()
        let before = fingerprint(catalog)
        // Hash the unchanged original catalog bytes as well as comparing values.
        // This is a local snapshot hash, not a claim of runtime/Wasm replay proof.
        let beforeHash = catalogDigest(catalog.tools.flatMap(\.schemaBytes))
        let history = try history(events: [
            call("write:v1", id: "later", time: 18),
            call("search:v1", id: "earlier", time: 18),
        ])
        let first = try ToolDeferral.project(catalog: catalog, revision: 7, window: window(),
                                             history: history, requestedIDs: ["read:v1"])
        let second = try ToolDeferral.project(catalog: catalog, revision: 7, window: window(),
                                              history: history, requestedIDs: ["read:v1"])
        XCTAssertEqual(first, second)
        XCTAssertEqual(first.projection, second.projection)
        XCTAssertEqual(first.ledger, second.ledger)
        XCTAssertEqual(first.projection.entries.map(\.id), ["search:v1", "read:v1", "write:v1"])
        _ = try ToolDeferral.load(catalog: catalog, revision: 7, requestedIDs: ["write:v1", "search:v1"])
        XCTAssertThrowsError(try ToolDeferral.project(catalog: catalog, revision: 7, window: window(),
            history: try self.history(events: [call("missing:v1", id: "bad", time: 12)]))) {
            XCTAssertEqual($0 as? ToolCatalogProjectionError, .unknownID("missing:v1"))
        }
        XCTAssertEqual(fingerprint(catalog), before)
        XCTAssertEqual(catalogDigest(catalog.tools.flatMap(\.schemaBytes)), beforeHash)
        XCTAssertEqual(try ToolDeferral.project(catalog: catalog, revision: 7, window: window(),
                                                history: history, requestedIDs: ["read:v1"]), first)
    }

    func testIncompleteHistoryKeepsSchemasAndUnknownCounts() throws {
        let catalog = try catalog()
        let incomplete = try ToolDeferral.project(catalog: catalog, revision: 7, window: window(),
            history: history(complete: false, events: [call("search:v1", id: "c1", time: 12)]))
        XCTAssertFalse(incomplete.projection.historyEligible)
        XCTAssertEqual(kinds(incomplete), ["search:v1:full", "read:v1:full", "write:v1:full"])
        XCTAssertEqual(incomplete.ledger.tools.map(\.invocationCount), [nil, nil, nil] as [Int?])
        XCTAssertEqual(incomplete.ledger.tools.map(\.suppliedTokenOverheadSaved), [0, 0, 0] as [Int?])
        XCTAssertEqual(incomplete.ledger.suppliedTokenOverheadSaved, 0)

        let missing = try ToolDeferral.project(catalog: catalog, revision: 7, window: window(), history: nil)
        XCTAssertFalse(missing.projection.historyEligible)
        XCTAssertEqual(kinds(missing), ["search:v1:full", "read:v1:full", "write:v1:full"])

        let empty = try ToolDeferral.project(catalog: catalog, revision: 7, window: window(),
                                             history: history(events: []))
        XCTAssertTrue(empty.projection.historyEligible)
        XCTAssertEqual(kinds(empty), ["search:v1:stub", "read:v1:stub", "write:v1:stub"])
        XCTAssertEqual(empty.ledger.suppliedTokenOverheadSaved, 278)
    }

    func testUnknownCountsStayUnknownAndStubsCanCostMore() throws {
        let unknown = try ToolCatalogProjector(revision: 1, tools: [
            tool("look:v1", search, schema: nil, name: nil),
        ])
        let unknownResult = try ToolDeferral.project(catalog: unknown, revision: 1, window: window(),
            history: ToolCatalogHistory(revision: 1, coverage: try ToolCatalogWindow(start: 0, end: 100),
                                        complete: true, invocations: []))
        XCTAssertTrue(unknownResult.ledger.tools[0].deferred)
        XCTAssertNil(unknownResult.ledger.tools[0].suppliedTokenOverheadSaved)
        XCTAssertNil(unknownResult.ledger.suppliedTokenOverheadSaved)

        let costly = try ToolCatalogProjector(revision: 1, tools: [
            tool("look:v1", search, schema: 2, name: 9),
        ], tokenCountBasis: "tokenizer:v1")
        let costlyResult = try ToolDeferral.project(catalog: costly, revision: 1, window: window(),
            history: ToolCatalogHistory(revision: 1, coverage: try ToolCatalogWindow(start: 0, end: 100),
                                        complete: true, invocations: []))
        XCTAssertEqual(costlyResult.ledger.tools[0].suppliedTokenOverheadSaved, -7)
        XCTAssertEqual(costlyResult.ledger.suppliedTokenOverheadSaved, -7)
        XCTAssertNil(costlyResult.ledger.measuredProviderSavings)
    }

    func testTraceEncodingPreservesUnknownsAndPerToolSavings() throws {
        let result = try ToolDeferral.project(catalog: catalog(), revision: 7, window: window(),
                                             history: history(events: []))
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let bytes = try encoder.encode(result.ledger)
        XCTAssertEqual(bytes, try encoder.encode(result.ledger))
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        XCTAssertEqual(json["revision"] as? Int, 7)
        XCTAssertEqual(json["accountingBasis"] as? String, "caller_supplied_token_counts")
        XCTAssertTrue(json["measuredProviderSavings"] is NSNull)
        XCTAssertEqual(json["suppliedTokenOverheadSaved"] as? Int, 278)
        let rows = try XCTUnwrap(json["tools"] as? [[String: Any]])
        XCTAssertEqual(rows.map { $0["toolID"] as? String }, ["search:v1", "read:v1", "write:v1"])
        XCTAssertEqual(rows.map { $0["suppliedTokenOverheadSaved"] as? Int }, [116, 77, 85])
    }

    func testWindowBoundariesAndLoadDoNotPersistExpansion() throws {
        let catalog = try catalog()
        let history = try history(events: [call("search:v1", id: "atStart", time: 10),
                                           call("read:v1", id: "atEnd", time: 20)])
        let result = try ToolDeferral.project(catalog: catalog, revision: 7, window: window(), history: history)
        XCTAssertEqual(kinds(result), ["search:v1:full", "read:v1:stub", "write:v1:stub"])
        _ = try ToolDeferral.load(catalog: catalog, revision: 7, requestedIDs: ["read:v1"])
        let expanded = try ToolDeferral.project(catalog: catalog, revision: 7, window: window(),
                                               history: history, requestedIDs: ["read:v1"])
        XCTAssertEqual(expanded.ledger.tools[1].suppliedTokenOverheadSaved, 0)
        XCTAssertEqual(try ToolDeferral.project(catalog: catalog, revision: 7, window: window(),
                                                history: history), result)
    }

    func testSkillIdentityUsesTheSameCatalogPath() throws {
        let catalog = try ToolCatalogProjector(revision: 3, tools: [
            tool("skill:summarize", search, schema: 40, name: 6),
            tool("search:v1", read, schema: 20, name: 2),
        ], tokenCountBasis: "tokenizer:v1")
        let result = try ToolDeferral.project(catalog: catalog, revision: 3, window: window(),
            history: ToolCatalogHistory(revision: 3, coverage: try ToolCatalogWindow(start: 0, end: 100),
                                        complete: true, invocations: [
                                            call("search:v1", id: "used", time: 11),
                                        ]))
        XCTAssertEqual(kinds(result), ["skill:summarize:stub", "search:v1:full"])
        XCTAssertEqual(result.ledger.tools.map(\.suppliedTokenOverheadSaved), [34, 0] as [Int?])
        let loaded = try ToolDeferral.load(catalog: catalog, revision: 3, requestedIDs: ["skill:summarize"])
        XCTAssertEqual(loaded[0].schemaBytes, search)
    }
}

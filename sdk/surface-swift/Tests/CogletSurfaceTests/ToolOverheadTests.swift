import XCTest
import CogletSurface

final class ToolOverheadTests: XCTestCase {
    typealias O = ToolOverhead
    private let window = O.Window(startInclusive: 10, endExclusive: 20)
    private let catalog = [O.Tool(id: "b:v1", schemaTokens: 7), O.Tool(id: "a:v1", schemaTokens: 12)]

    private func request(_ id: String = "r1", _ time: Int64 = 10,
                         tools: [O.Tool]? = nil, calls: [O.Invocation] = [],
                         catalogComplete: Bool = true, invocationsComplete: Bool = true) -> O.Request {
        O.Request(id: id, time: time, catalogComplete: catalogComplete,
                  invocationsComplete: invocationsComplete, tools: tools ?? catalog, invocations: calls)
    }

    private func report(_ requests: [O.Request], window: O.Window? = nil) throws -> O.Report {
        try O.report(scopeID: "session:1", tokenCountBasis: "tokenizer:v1",
                     requests: requests, window: window ?? self.window)
    }

    private func reject(_ requests: [O.Request], _ error: O.Refusal,
                        file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try report(requests), file: file, line: line) {
            XCTAssertEqual($0 as? O.Refusal, error, file: file, line: line)
        }
    }

    func testToolOverheadUsageExample() throws {
        let overhead = try ToolOverhead.report(
            scopeID: "session:1", tokenCountBasis: "caller-counts:v1",
            requests: [ToolOverhead.Request(
                id: "request:1", time: 10, catalogComplete: true, invocationsComplete: true,
                tools: [ToolOverhead.Tool(id: "search:v1", schemaTokens: 12)],
                invocations: [])],
            window: ToolOverhead.Window(startInclusive: 10, endExclusive: 20))
        XCTAssertEqual(overhead.totals.unusedSuppliedSchemaTokens, 12)
        XCTAssertNil(overhead.measuredProviderSavings)
    }

    func testToolOverheadValidReferenceVectors() throws {
        let records = [request("before", 9), request("r1", 10, calls: [
            .init(id: "i1", toolID: "a:v1"), .init(id: "i2", toolID: "a:v1")]),
                       request("r2", 19), request("after", 20)]
        let result = try report(records)
        XCTAssertEqual(result.validatedRequests, 4)
        XCTAssertEqual(result.selectedRequests, 2)
        XCTAssertEqual(result.tools.map(\.toolID), ["a:v1", "b:v1"])
        XCTAssertEqual(result.tools.map(\.schemaTokens), [12, 7])
        let a = result.tools[0].counts
        XCTAssertEqual([a.exposures, a.invocations, a.requestsWithInvocation, a.unusedExposures,
                        a.suppliedSchemaTokens, a.unusedSuppliedSchemaTokens], [2, 2, 1, 1, 24, 12])
        let b = result.tools[1].counts
        XCTAssertEqual([b.exposures, b.invocations, b.requestsWithInvocation, b.unusedExposures,
                        b.suppliedSchemaTokens, b.unusedSuppliedSchemaTokens], [2, 0, 0, 2, 14, 14])
        let t = result.totals
        XCTAssertEqual([t.exposures, t.invocations, t.requestsWithInvocation, t.unusedExposures,
                        t.suppliedSchemaTokens, t.unusedSuppliedSchemaTokens], [4, 2, 1, 3, 38, 26])
        XCTAssertEqual(result.accountingBasis, "caller_supplied_schema_token_counts")
        XCTAssertNil(result.measuredProviderSavings)
        XCTAssertEqual(result.scopeID, "session:1")
        XCTAssertEqual(result.tokenCountBasis, "tokenizer:v1")
        XCTAssertEqual(result.window, window)
        // A later call does not retroactively erase the first request's overhead.
        let laterUse = try report([request(), request("r2", 11, calls: [.init(id: "i", toolID: "a:v1")])])
        XCTAssertEqual(laterUse.tools[0].counts.unusedSuppliedSchemaTokens, 12)
    }

    func testToolOverheadEmptyWindowAndCatalog() throws {
        for records in [[request("outside", 20)], [request(tools: [])]] {
            let result = try report(records)
            XCTAssertTrue(result.tools.isEmpty)
            XCTAssertEqual(result.totals.exposures, 0)
            XCTAssertEqual(result.totals.invocations, 0)
            XCTAssertEqual(result.totals.unusedSuppliedSchemaTokens, 0)
        }
        XCTAssertEqual(try report([request("outside", 20)]).selectedRequests, 0)
        XCTAssertEqual(try report([request(tools: [])]).selectedRequests, 1)
        reject([], .noRequests)
        for w in [O.Window(startInclusive: 10, endExclusive: 10),
                  O.Window(startInclusive: 20, endExclusive: 10),
                  O.Window(startInclusive: -1, endExclusive: 20),
                  O.Window(startInclusive: 0, endExclusive: O.maximumTime + 1)] {
            XCTAssertThrowsError(try report([request()], window: w))
        }
    }

    func testToolOverheadInvalidInputOutsideWindow() throws {
        let good = request()
        reject([good, request("r1", 30)], .duplicateRequest)
        reject([good, request("r2", 30, catalogComplete: false)], .incompleteObservation)
        reject([good, request("r2", 30, invocationsComplete: false)], .incompleteObservation)
        reject([good, request("r2", 30, tools: [.init(id: "a:v1", schemaTokens: 13)])], .inconsistentTokenCount)
        reject([good, request("r2", 9)], .regressedTime)
        reject([good, request("r2", O.maximumTime + 1)], .invalidTime)
        reject([request("negative", -1)], .invalidTime)
        reject([good, request("r2", 30, tools: catalog + catalog)], .duplicateTool)
        let call = O.Invocation(id: "i", toolID: "a:v1")
        reject([request(calls: [call]), request("r2", 30, calls: [call])], .duplicateInvocation)
        reject([good, request("r2", 30, calls: [call, call])], .duplicateInvocation)
        reject([good, request("r2", 30, calls: [.init(id: "i", toolID: "missing")])], .absentTool)
        for n in [Int64(-1), O.maximumSchemaTokens + 1] {
            reject([good, request("r2", 30, tools: [.init(id: "bad", schemaTokens: n)])], .invalidTokenCount)
        }
        for id in ["", String(repeating: "x", count: 129), "é", "a\n", "with space"] {
            reject([good, request(id, 30)], .invalidIdentity)
            reject([good, request("r2", 30, tools: [.init(id: id, schemaTokens: 0)])], .invalidIdentity)
            reject([good, request("r2", 30, calls: [.init(id: id, toolID: "a:v1")])], .invalidIdentity)
            reject([good, request("r2", 30, calls: [.init(id: "i", toolID: id)])], .invalidIdentity)
            XCTAssertThrowsError(try O.report(scopeID: id, tokenCountBasis: "basis", requests: [good], window: window))
            XCTAssertThrowsError(try O.report(scopeID: "scope", tokenCountBasis: id, requests: [good], window: window))
        }
    }

    func testToolOverheadLimits() throws {
        let tools = (0...O.maximumToolsPerRequest).map { O.Tool(id: "t\($0)", schemaTokens: 0) }
        XCTAssertEqual(try report([request(tools: Array(tools.dropLast()))]).tools.count, 128)
        reject([request(), request("outside", 30, tools: tools)], .toolLimit)
        let calls = (0...O.maximumInvocationsPerRequest).map { O.Invocation(id: "i\($0)", toolID: "a:v1") }
        XCTAssertEqual(try report([request(calls: Array(calls.dropLast()))]).totals.invocations, 256)
        reject([request(), request("outside", 30, calls: calls)], .invocationLimit)
        let requests = (0...O.maximumRequests).map { request("r\($0)", 30, tools: []) }
        XCTAssertEqual(try report(Array(requests.dropLast())).validatedRequests, 10_000)
        reject(requests, .requestLimit)
        let batches = stride(from: 0, to: 10_000, by: 100).map { n in
            request("r\(n)", 30, tools: (n..<(n + 100)).map { .init(id: "t\($0)", schemaTokens: 1) })
        }
        XCTAssertEqual(try report(batches).selectedRequests, 0)
        reject(batches + [request("extra", 30, tools: [.init(id: "extra", schemaTokens: 0)])], .distinctToolLimit)
        let boundary = try report([request(timeAtMaximumMinusOne, O.maximumTime - 1,
                                          tools: [.init(id: String(repeating: "x", count: 128),
                                                        schemaTokens: O.maximumSchemaTokens)])],
                                  window: .init(startInclusive: 0, endExclusive: O.maximumTime))
        XCTAssertEqual(boundary.totals.unusedSuppliedSchemaTokens, O.maximumSchemaTokens)
        // Maximum supplied-token total exceeds 32-bit arithmetic, remains exact.
        let largeCatalog = (0..<128).map { O.Tool(id: "t\($0)", schemaTokens: O.maximumSchemaTokens) }
        let large = (0..<10_000).map { request("r\($0)", tools: largeCatalog) }
        XCTAssertEqual(try report(large).totals.suppliedSchemaTokens, 1_280_000_000_000_000)
    }

    private let timeAtMaximumMinusOne = "boundary"

    func testToolOverheadAtomicRefusalAndDeterministicReplay() throws {
        let input = [request(), request("same-time", 10, calls: [.init(id: "i", toolID: "b:v1")])]
        let original = input
        let expected = try report(input)
        for _ in 0..<10 {
            XCTAssertEqual(try report(input), expected)
            reject(input + [request("bad", 30, invocationsComplete: false)], .incompleteObservation)
            XCTAssertEqual(try report(input), expected)
        }
        XCTAssertEqual(input, original)
        let reorderedCatalogs = input.map {
            O.Request(id: $0.id, time: $0.time, catalogComplete: true, invocationsComplete: true,
                      tools: $0.tools.reversed(), invocations: $0.invocations.reversed())
        }
        XCTAssertEqual(try report(reorderedCatalogs), expected)
    }
}

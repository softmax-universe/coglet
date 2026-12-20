import Foundation
import XCTest
import CogletSurface

final class BeliefLedgerTests: XCTestCase {
    typealias L = BeliefLedger
    func claim(_ id: String, _ value: String = "x", _ at: UInt64 = 1,
               entity: String = "device:7", predicate: String = "location", verified: Bool = false) -> L.Observation {
        .init(id: id, entity: entity, predicate: predicate, value: value, source: "source:\(id)", observedAt: at,
              verified: verified ? .init(check: "check", expected: "true") : nil)
    }
    func edge(_ from: String, _ to: String, _ relation: L.Relation, _ at: UInt64 = 2) -> L.Edge {
        .init(from: from, to: to, relation: relation, effectiveAt: at)
    }
    func result(_ id: String, _ value: String = "true", check: String = "check") -> L.CashOut {
        .init(claim: id, check: check, result: value)
    }
    func refused(_ l: inout L, _ b: L.Batch, _ error: L.Failure, file: StaticString = #filePath, line: UInt = #line) throws {
        let old = l, bytes = try l.snapshot()
        XCTAssertThrowsError(try l.append(b), file: file, line: line) {
            XCTAssertEqual($0 as? L.Failure, error, file: file, line: line)
        }
        XCTAssertEqual(l, old, file: file, line: line)
        XCTAssertEqual(try l.snapshot(), bytes, file: file, line: line)
    }
    func testPreserveResolveAndAbstain() throws {
        var l = L()
        try l.append(.init(observations: [claim("b", "hall", 20), claim("a", "kitchen", 10)],
                           edges: [edge("a", "b", .conflicts, 20)]))
        XCTAssertEqual(l.observations.map(\.source), ["source:b", "source:a"])
        XCTAssertEqual(l.resolve(entity: nil, predicate: "location", at: 100), .abstain(.identityRequired))
        XCTAssertEqual(l.resolve(entity: "", predicate: "location", at: 100), .abstain(.identityRequired))
        XCTAssertEqual(l.resolve(entity: "device", predicate: "location", at: 100), .abstain(.noEvidence))
        XCTAssertEqual(l.resolve(entity: "device:7", predicate: "location", at: 9), .abstain(.noEvidence))
        XCTAssertEqual(l.resolve(entity: "device:7", predicate: "location", at: 10), .belief([claim("a", "kitchen", 10)]))
        XCTAssertEqual(l.resolve(entity: "device:7", predicate: "location", at: 20), .abstain(.conflict(["a", "b"])))
        try l.append(.init(edges: [edge("b", "a", .supersedes, 30)]))
        XCTAssertEqual(l.resolve(entity: "device:7", predicate: "location", at: 29), .abstain(.conflict(["a", "b"])))
        XCTAssertEqual(l.resolve(entity: "device:7", predicate: "location", at: 30), .belief([claim("b", "hall", 20)]))
        try l.append(.init(observations: [claim("c", "hall", 40)], edges: [edge("c", "b", .refutes, 40)]))
        XCTAssertEqual(l.resolve(entity: "device:7", predicate: "location", at: .max), .belief([claim("c", "hall", 40)]))
        XCTAssertEqual(l.observations.count, 3) // retiring the retiree never resurrects a

        var unicode = L()
        let composed = "é", decomposed = "e\u{301}"
        XCTAssertEqual(composed, decomposed) // Swift equality is not our identity contract.
        try unicode.append(.init(observations: [claim(composed, "x", entity: composed),
                                                claim(decomposed, "y", entity: decomposed),
                                                claim("agree", "x", entity: composed)]))
        XCTAssertEqual(unicode.resolve(entity: composed, predicate: "location", at: 1),
                       .belief([claim("agree", "x", entity: composed), claim(composed, "x", entity: composed)]))
        XCTAssertEqual(unicode.resolve(entity: decomposed, predicate: "location", at: 1),
                       .belief([claim(decomposed, "y", entity: decomposed)]))
        try unicode.append(.init(edges: [edge("agree", composed, .conflicts)]))
        XCTAssertEqual(unicode.resolve(entity: composed, predicate: "location", at: 2), .abstain(.conflict(["agree", composed])))
        // Values too compare bytes, not normalized graphemes.
        var values = L()
        try values.append(.init(observations: [claim("a", composed), claim("b", decomposed)]))
        XCTAssertEqual(values.contradictionDensity(at: 1).conflicting, 2)
        var copy = unicode
        var exported = unicode.observations
        exported.removeAll()
        try copy.append(.init(observations: [claim("copy")]))
        XCTAssertEqual(unicode.observations.count, 3)
        XCTAssertEqual(exported.count, 0)
        XCTAssertEqual(copy.observations.count, 4)
    }
    func testAtomicCashOutAndGraphRefusals() throws {
        for relation: L.Relation in [.supersedes, .refutes] {
            var l = L()
            try refused(&l, .init(observations: [claim("a", verified: true)]), .cashOutRequired("a"))
            try l.append(.init(observations: [claim("a", verified: true)], cashOut: [result("a")]))
            try refused(&l, .init(observations: [claim("b")]), .cashOutRequired("a"))
            try refused(&l, .init(observations: [claim("b")], cashOut: [result("a", "false")]), .cashOutFailed("a"))
            try refused(&l, .init(observations: [claim("b")], edges: [edge("b", "a", .conflicts)],
                                 cashOut: [result("a", "false")]), .cashOutFailed("a"))
            // Future retirement exempts the full-history obligation, but not intermediate reads.
            try l.append(.init(observations: [claim("b", "y")], edges: [edge("b", "a", relation, 100)],
                               cashOut: [result("a", "false")]))
            XCTAssertEqual(l.resolve(entity: "device:7", predicate: "location", at: 2), .abstain(.conflict(["a", "b"])))
            try l.append(.init(observations: [claim("c")], cashOut: [result("a", "false")]))
            XCTAssertEqual(try L.reload(l.snapshot()), l)
        }
        var l = L()
        try refused(&l, .init(observations: [claim("a", verified: true), claim("b")],
                             edges: [edge("b", "a", .refutes)]), .cashOutRequired("a"))
        for (results, error): ([L.CashOut], L.Failure) in [
            ([result("a"), result("a")], .duplicate), ([result("missing")], .invalid("cash-out claim")),
            ([result("a", check: "wrong")], .invalid("cash-out check"))] {
            try refused(&l, .init(observations: [claim("a", verified: true)], cashOut: results), error)
        }
        try refused(&l, .init(observations: [claim("a")], cashOut: [result("a")]), .invalid("cash-out check"))
        try l.append(.init(observations: [claim("a"), claim("b", "y", 2), claim("c", "z", 3)]))
        try refused(&l, .init(), .invalid("empty mutation"))
        try refused(&l, .init(observations: [claim("a")]), .duplicate)
        try refused(&l, .init(edges: [edge("a", "absent", .conflicts)]), .missingEndpoint)
        try refused(&l, .init(edges: [edge("a", "a", .refutes)]), .invalid("edge scope/time"))
        try refused(&l, .init(edges: [edge("a", "b", .supersedes, 1)]), .invalid("edge scope/time"))
        try refused(&l, .init(edges: [edge("a", "b", .conflicts, 3), edge("b", "a", .conflicts, 4)]), .duplicate)
        try refused(&l, .init(edges: [edge("a", "b", .supersedes, 3), edge("b", "c", .refutes, 3),
                                     edge("c", "a", .supersedes, 3)]), .cycle)
        for other in [claim("d", entity: "other"), claim("d", predicate: "temperature")] {
            try refused(&l, .init(observations: [other], edges: [edge("d", "a", .refutes)]), .invalid("edge scope/time"))
        }
        try l.append(.init(edges: [edge("b", "a", .supersedes, 3)]))
        try refused(&l, .init(edges: [edge("b", "a", .supersedes, 4)]), .duplicate)
    }
    func testDensityBoundsAndSnapshotReplay() throws {
        var l = L()
        XCTAssertEqual(l.contradictionDensity(at: 0).active, 0)
        XCTAssertEqual(l.contradictionDensity(at: 0).per100, 0)
        try l.append(.init(observations: [claim("a", "x"), claim("b", "y"), claim("c", "z"),
                                         claim("d", "other", 0, entity: "unrelated")], edges: [edge("a", "b", .conflicts, 1)]))
        XCTAssertEqual(l.contradictionDensity(at: 0).active, 1)
        XCTAssertEqual(l.contradictionDensity(at: 0).conflicting, 0)
        XCTAssertEqual(l.contradictionDensity(at: 1).active, 4)
        XCTAssertEqual(l.contradictionDensity(at: 1).conflicting, 3)
        XCTAssertEqual(l.contradictionDensity(at: 1).per100, 75)
        try l.append(.init(edges: [edge("c", "a", .supersedes), edge("c", "b", .refutes)]))
        XCTAssertEqual(l.contradictionDensity(at: 2).active, 2)
        XCTAssertEqual(l.contradictionDensity(at: 2).conflicting, 0)
        let bytes = try l.snapshot(), restored = try L.reload(bytes)
        XCTAssertEqual(restored, l)
        XCTAssertEqual(try restored.snapshot(), bytes)
        for at: UInt64 in [0, 1, 2, .max] {
            XCTAssertEqual(restored.resolve(entity: "device:7", predicate: "location", at: at), l.resolve(entity: "device:7", predicate: "location", at: at))
            XCTAssertEqual(restored.contradictionDensity(at: at), l.contradictionDensity(at: at))
        }
        for bad in ["{}", "{\"version\":2,\"batches\":[]}", "{\"version\":1,\"version\":1,\"batches\":[]}",
                    "{\"version\":1,\"batches\":[],\"extra\":1}", "{\"version\":1.0,\"batches\":[]}",
                    String(decoding: bytes.dropLast(), as: UTF8.self)] {
            XCTAssertThrowsError(try L.reload(Data(bad.utf8)))
        }
        for pair in [("\"to\":\"a\"", "\"to\":\"missing\""), ("\"source\":", "\"extra\":1,\"source\":")] {
            XCTAssertThrowsError(try L.reload(Data(String(decoding: bytes, as: UTF8.self).replacingOccurrences(of: pair.0, with: pair.1).utf8)))
        }
        var verified = L()
        try verified.append(.init(observations: [claim("v", verified: true)], cashOut: [result("v")]))
        let corrupt = String(decoding: try verified.snapshot(), as: UTF8.self).replacingOccurrences(of: "\"result\":\"true\"", with: "\"result\":\"false\"")
        XCTAssertThrowsError(try L.reload(Data(corrupt.utf8))) { XCTAssertEqual($0 as? L.Failure, .cashOutFailed("v")) }
        // Input bound is inclusive, including accepted JSON whitespace.
        var padded = bytes
        padded.append(Data(repeating: 32, count: L.maxSnapshotBytes - padded.count))
        XCTAssertEqual(try L.reload(padded), l)
        padded.append(32)
        XCTAssertThrowsError(try L.reload(padded)) { XCTAssertEqual($0 as? L.Failure, .limit) }

        var bounds = L()
        let maxID = String(repeating: "é", count: 64), maxValue = String(repeating: "é", count: 2048)
        try bounds.append(.init(observations: [.init(id: maxID, entity: maxID, predicate: maxID, value: maxValue,
                                                   source: maxID, observedAt: .max)]))
        try refused(&bounds, .init(observations: [claim("over", maxValue + "x")]), .invalid("observation"))
        try refused(&bounds, .init(observations: [claim("over", entity: maxID + "x")]), .invalid("observation"))
        for field in 0..<5 {
            let c = L.Observation(id: field == 0 ? "" : "new", entity: field == 1 ? "" : "e",
                                  predicate: field == 2 ? "" : "p", value: field == 3 ? "" : "v",
                                  source: field == 4 ? "" : "s", observedAt: 0)
            try refused(&bounds, .init(observations: [c]), .invalid("observation"))
        }
        try bounds.append(.init(observations: (1..<L.maxRecords).map { claim("r\($0)") }))
        try refused(&bounds, .init(observations: [claim("overflow")]), .limit)
        var edges = L()
        let allEdges = (0..<33).flatMap { i in ((i + 1)..<33).map { j in edge("r\(i)", "r\(j)", .conflicts) } }
        try edges.append(.init(observations: (0..<33).map { claim("r\($0)") }, edges: Array(allEdges.prefix(L.maxEdges))))
        try refused(&edges, .init(edges: [allEdges[L.maxEdges]]), .limit)
        var tooBig = L()
        try refused(&tooBig, .init(observations: (0..<256).map { claim("r\($0)", String(repeating: "x", count: 4096)) }), .limit)
        let expected = String(repeating: "é", count: 512)
        let v = L.Observation(id: "v", entity: "e", predicate: "p", value: "v", source: "s", observedAt: 0,
                              verified: .init(check: maxID, expected: expected))
        try tooBig.append(.init(observations: [v], cashOut: [.init(claim: "v", check: maxID, result: expected)]))
        try refused(&tooBig, .init(observations: [claim("new")], cashOut: [.init(claim: "v", check: maxID, result: expected + "x")]), .invalid("cash-out"))
        // 16 verified claims * 256 accepted batches = exactly 4096 retained results.
        var history = L()
        let claims = (0..<16).map { claim("v\($0)", verified: true) }
        let results = (0..<16).map { result("v\($0)") }
        try history.append(.init(observations: claims, cashOut: results))
        let mutations = (0..<24).flatMap { i in ((i + 1)..<24).map { j in edge("r\(i)", "r\(j)", .conflicts) } }
        try history.append(.init(observations: (0..<24).map { claim("r\($0)") }, cashOut: results))
        for e in mutations.prefix(254) { try history.append(.init(edges: [e], cashOut: results)) }
        try refused(&history, .init(edges: [mutations[254]], cashOut: results), .limit)
        XCTAssertEqual(try L.reload(history.snapshot()), history)
    }
}

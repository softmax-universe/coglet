import Foundation
import XCTest
import CogletSurface

final class SkillCapsuleTests: XCTestCase {
    // Same annotated archive as the Go SDK, with independently Node-pinned hashes.
    private let fixture = #"""
{
 "sourceSkill":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
 "parameters":{"item":"string"},"bindings":{"item":"oak"},
 "steps":[
  {"region":{"op":"inventory.select","args":{"record":{"item":{"param":"item"}}},
   "pre":[{"path":["available"],"equals":{"param":"item"}},{"path":["ready"],"equals":{"literal":true}}],
   "writes":[{"path":["selected"],"value":{"param":"item"}}],"post":[{"path":["selected"],"equals":{"param":"item"}}]},
   "recorded":{"args":{"item":"oak"},"before":{"available":"oak","selected":null,"staged":null,"ready":true},"after":{"available":"oak","selected":"oak","staged":null,"ready":true}}},
  {"region":{"op":"inventory.stage","args":{"record":{"item":{"state":["selected"]}}},
   "pre":[{"path":["selected"],"equals":{"param":"item"}}],
   "writes":[{"path":["staged"],"value":{"state":["selected"]}}],"post":[{"path":["staged"],"equals":{"param":"item"}}]},
   "recorded":{"args":{"item":"oak"},"before":{"available":"oak","selected":"oak","staged":null,"ready":true},"after":{"available":"oak","selected":"oak","staged":"oak","ready":true}}}
 ],"residual":{"op":"llm.complete","instructions":"Reconsider the source skill using the current inventory observation."}}
"""#
    private let initial = #"{"available":"birch","selected":null,"staged":null,"ready":true}"#
    private func data(_ s: String) -> Data { Data(s.utf8) }
    private func compile(_ s: String? = nil) throws -> SkillCapsule {
        try SkillCapsule.compile(recorded: data(s ?? fixture))
    }
    private func replay(_ capsule: SkillCapsule, _ state: String? = nil) throws -> SkillCapsule.Result {
        try capsule.replay(params: data(#"{"item":"birch"}"#), initialState: data(state ?? initial))
    }
    private func mutate(_ body: (inout [String: Any]) -> Void) throws -> String {
        var object = try XCTUnwrap(JSONSerialization.jsonObject(with: data(fixture)) as? [String: Any])
        body(&object)
        return String(decoding: try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]), as: UTF8.self)
    }
    private func region(_ object: inout [String: Any], _ i: Int, _ body: (inout [String: Any]) -> Void) {
        var steps = object["steps"] as! [[String: Any]]
        var r = steps[i]["region"] as! [String: Any]
        body(&r); steps[i]["region"] = r; object["steps"] = steps
    }
    private func observed(_ object: inout [String: Any], _ i: Int, _ body: (inout [String: Any]) -> Void) {
        var steps = object["steps"] as! [[String: Any]]
        var r = steps[i]["recorded"] as! [String: Any]
        body(&r); steps[i]["recorded"] = r; object["steps"] = steps
    }

    func testDeterministicReplay() throws {
        var recording = data(fixture)
        let original = recording
        let capsule = try SkillCapsule.compile(recorded: recording)
        XCTAssertEqual(recording, original)
        XCTAssertEqual(capsule.traceDigest, "sha256:c38314738ccd3fb4fce7118635a26a4a786b68621e77afbe9d2433eaf312800a")
        recording.resetBytes(in: 0..<recording.count)
        let result = try replay(capsule)
        XCTAssertEqual(result.status, "completed")
        XCTAssertNil(result.residual)
        XCTAssertEqual(result.state, data(#"{"available":"birch","ready":true,"selected":"birch","staged":"birch"}"#))
        XCTAssertEqual(result.actions.map(\.op), ["inventory.select", "inventory.stage"])
        XCTAssertEqual(result.actions.map(\.args), [data(#"{"item":"birch"}"#), data(#"{"item":"birch"}"#)])
        XCTAssertEqual(result.stateHash, "sha256:7c60eedb7e413e21207aad8b592c982ce7341366bb778340b6d38bd18e954bec")
        for _ in 0..<5 { XCTAssertEqual(try replay(capsule), result) }
        var snapshot = result.state
        snapshot.resetBytes(in: 0..<snapshot.count)
        XCTAssertEqual(try replay(capsule), result)
    }

    func testGuardTripPreservesEntry() throws {
        let capsule = try compile()
        let first = try replay(capsule, initial.replacingOccurrences(of: "true", with: "false"))
        XCTAssertEqual(first.status, "residual")
        XCTAssertEqual(first.actions.count, 0)
        XCTAssertEqual(first.residual?.reason, "precondition")
        XCTAssertEqual(first.residual?.region, 0)
        XCTAssertEqual(first.residual?.op, "llm.complete")
        XCTAssertEqual(first.residual?.sourceSkill, "sha256:" + String(repeating: "a", count: 64))
        XCTAssertEqual(first.residual?.params, data(#"{"item":"birch"}"#))
        XCTAssertEqual(first.residual?.state, first.state)
        XCTAssertEqual(first.state, data(#"{"available":"birch","ready":false,"selected":null,"staged":null}"#))
        let changed = try mutate { object in
            self.region(&object, 1) { $0["post"] = [["path": ["staged"], "equals": ["literal": "oak"]]] }
        }
        let late = try replay(compile(changed))
        XCTAssertEqual(late.residual?.reason, "postcondition")
        XCTAssertEqual(late.residual?.region, 1)
        XCTAssertEqual(late.actions.count, 1)
        XCTAssertEqual(late.state, data(#"{"available":"birch","ready":true,"selected":"birch","staged":null}"#))
        // A numeric one must never satisfy a boolean true guard.
        let numeric = try replay(capsule, initial.replacingOccurrences(of: "true", with: "1"))
        XCTAssertEqual(numeric.residual?.reason, "precondition")
        // Missing write parent is also atomic, even after a tentative write.
        let binding = try mutate { object in
            for i in 0..<2 {
                self.observed(&object, i) { o in
                    for key in ["before", "after"] {
                        var state = o[key] as! [String: Any]
                        state["extra"] = (i == 1 && key == "after") ? ["child": 1] : [:]
                        o[key] = state
                    }
                }
            }
            self.region(&object, 1) { r in
                var writes = r["writes"] as! [[String: Any]]
                writes.append(["path": ["extra", "child"], "value": ["literal": 1]])
                r["writes"] = writes
            }
        }
        let bound = try replay(compile(binding))
        XCTAssertEqual(bound.residual?.reason, "state binding")
        XCTAssertEqual(bound.actions.count, 1)
        XCTAssertEqual(bound.state, late.state)

    }

    func testUngroundedTraceRefusal() throws {
        let changes: [(inout [String: Any]) -> Void] = [
            { $0["extra"] = true },
            { $0["sourceSkill"] = "sha256:bad" },
            { $0["parameters"] = [:]; $0["bindings"] = [:] },
            { $0["parameters"] = ["item": "string", "extra": "string"]; $0["bindings"] = ["item": "oak", "extra": "unused"] },
            { $0["bindings"] = ["item": true] },
            { $0["steps"] = [] },
            { $0["residual"] = ["op": "manage.patch", "instructions": "x"] },
            { $0["residual"] = ["op": "llm.complete", "instructions": "  "] },
            { o in self.observed(&o, 0) { $0.removeValue(forKey: "after") } },
            { o in self.observed(&o, 0) { $0["args"] = NSNull() } },
            { o in self.observed(&o, 0) { $0["after"] = [:] } },
            { o in self.observed(&o, 0) { $0["before"] = [] } },
            { o in self.observed(&o, 1) { $0["before"] = [:] } },
            { o in self.region(&o, 0) { $0["pre"] = [] } },
            { o in self.region(&o, 0) { $0["args"] = ["js": "eval()"] } },
            { o in self.region(&o, 0) { $0["args"] = ["param": "missing"] } },
            { o in self.region(&o, 0) { $0["args"] = ["param": "item", "literal": 1] } }
        ]
        for (i, change) in changes.enumerated() {
            XCTAssertThrowsError(try compile(mutate(change)), "mutation \(i)")
        }
        for blank in ["\u{FEFF}", "\u{00A0}", "\u{2000}\u{2028}\u{3000}"] {
            XCTAssertThrowsError(try compile(mutate { $0["residual"] = ["op": "llm.complete", "instructions": blank] }))
        }
        // ECMAScript trim leaves zero-width space and NEXT LINE intact.
        for nonblank in ["\u{200B}", "\u{0085}"] {
            _ = try compile(mutate { $0["residual"] = ["op": "llm.complete", "instructions": nonblank] })
        }
        for op in ["manage.patch", "factory.request", "llm.complete", "inventory.bad-op", "inventory.select\n", "fs"] {
            XCTAssertThrowsError(try compile(mutate { o in self.region(&o, 0) { $0["op"] = op } }))
        }
        for name in ["constructor", "prototype", "__proto__", "a\n", "1bad"] {
            XCTAssertThrowsError(try compile(mutate { o in self.region(&o, 0) {
                $0["writes"] = [["path": [name], "value": ["param": "item"]]]
            } }))
        }
        for raw in [fixture + "{}", fixture.replacingOccurrences(of: #""item":"string""#, with: #""item":"string","\u0069tem":"string""#),
                    fixture.replacingOccurrences(of: "oak", with: #"\ud800"#), fixture.replacingOccurrences(of: "oak", with: #"\udc00"#)] {
            XCTAssertThrowsError(try compile(raw))
        }
        var badUTF8 = data(fixture); badUTF8[10] = 255
        XCTAssertThrowsError(try SkillCapsule.compile(recorded: badUTF8))
    }

    func testCapsuleBounds() throws {
        let capsule = try compile()
        for state in ["null", "[]", String(repeating: " ", count: 65537), String(repeating: "[", count: 129) + "0" + String(repeating: "]", count: 129),
                      #"{"v":["# + String(repeating: "1e20,", count: 8400) + "0]}"] {
            XCTAssertThrowsError(try replay(capsule, state))
        }
        for params in ["{}", "null", #"{"item":true}"#, #"{"item":"oak","extra":"x"}"#, #"{"item":"oak","item":"oak"}"#] {
            XCTAssertThrowsError(try capsule.replay(params: data(params), initialState: data(initial)))
        }
        let limitMutations: [(inout [String: Any]) -> Void] = [
            { $0["steps"] = Array(repeating: ($0["steps"] as! [[String: Any]])[0], count: 65) },
            { $0["steps"] = [($0["steps"] as! [[String: Any]])[0]] },
            { $0["residual"] = ["op": "llm.complete", "instructions": String(repeating: "😀", count: 2000) + "a"] },
            { o in self.region(&o, 0) { r in r["pre"] = Array(repeating: (r["pre"] as! [[String: Any]])[0], count: 33) } },
            { o in self.region(&o, 0) { r in r["post"] = Array(repeating: (r["post"] as! [[String: Any]])[0], count: 33) } },
            { o in self.region(&o, 0) { r in r["writes"] = Array(repeating: (r["writes"] as! [[String: Any]])[0], count: 33) } },
            { o in self.region(&o, 0) { $0["writes"] = [["path": Array(repeating: "a", count: 17), "value": ["param": "item"]]] } },
            { o in self.region(&o, 0) { r in
                var e: [String: Any] = ["param": "item"]
                for _ in 0..<17 { e = ["record": ["a": e]] }; r["args"] = e
            } },
            { o in
                var p: [String: String] = [:], b: [String: String] = [:]
                for i in 0..<33 { p["p\(i)"] = "string"; b["p\(i)"] = "x" }
                o["parameters"] = p; o["bindings"] = b
            }
        ]
        for (i, change) in limitMutations.enumerated() {
            XCTAssertThrowsError(try compile(mutate(change)), "limit \(i)")
        }
        let padded = fixture + String(repeating: " ", count: 65536 - fixture.utf8.count)
        _ = try compile(padded)
        XCTAssertThrowsError(try compile(padded + " "))
        _ = try compile(mutate { $0["residual"] = ["op": "llm.complete", "instructions": String(repeating: "😀", count: 2000)] })
        // Exactly depth 128 is accepted; depth 129 refuses even small input.
        let depth128 = #"{"v":"# + String(repeating: "[", count: 127) + "0" + String(repeating: "]", count: 127) + "}"
        XCTAssertEqual(try replay(capsule, depth128).status, "residual")
        XCTAssertThrowsError(try replay(capsule, depth128.replacingOccurrences(of: "0", with: "[0]")))
    }

    func testParallelAssignmentAndExpandedArguments() throws {
        let parallel = try mutate { o in self.region(&o, 0) { r in
            var writes = r["writes"] as! [[String: Any]]
            writes.append(["path": ["staged"], "value": ["state": ["selected"]]])
            r["writes"] = writes
        } }
        XCTAssertEqual(try replay(compile(parallel)).status, "completed")
        let expanded = try mutate { o in
            let before: [String: Any] = ["ready": true]
            let after: [String: Any] = ["ready": true, "value": "oak"]
            let guardReady: [[String: Any]] = [["path": ["ready"], "equals": ["literal": true]]]
            let r: [String: Any] = ["op": "offline.copy",
                "args": ["record": ["first": ["param": "item"], "second": ["param": "item"]]],
                "pre": guardReady, "post": guardReady,
                "writes": [["path": ["value"], "value": ["param": "item"]]]]
            o["steps"] = [
                ["region": r, "recorded": ["args": ["first": "oak", "second": "oak"], "before": before, "after": after]],
                ["region": r, "recorded": ["args": ["first": "oak", "second": "oak"], "before": after, "after": after]]
            ]
        }
        let capsule = try compile(expanded)
        for n in [32750, 35000] {
            let item = String(repeating: "v", count: n)
            let result = try capsule.replay(params: data("{\"item\":\"" + item + "\"}"),
                                            initialState: data(#"{"ready":true}"#))
            XCTAssertEqual(result.status, n == 32750 ? "completed" : "residual")
            if n == 35000 {
                XCTAssertEqual(result.residual?.reason, "state binding")
                XCTAssertTrue(result.actions.isEmpty)
                XCTAssertEqual(result.state, data(#"{"ready":true}"#))
            }
        }
    }

    func testByteExactUnicodeAndAllJSONValues() throws {
        let capsule = try compile()
        // Refusal keeps arbitrary state data, with byte-distinct composed keys.
        let state = #"{"é":"é","e\u0301":"e\u0301","😀":[null,true,false,0,-0,0.000001,1e-7,1e20,1e21],"\ue000":{},"escape":"\\u2028","separator":"\u2028"}"#
        let result = try replay(capsule, state)
        let expected = #"{"escape":"\\u2028","é":"é","separator":" ","é":"é","😀":[null,true,false,0,0,0.000001,1e-7,100000000000000000000,1e+21],"":{}}"#
        XCTAssertEqual(result.state, data(expected))
        XCTAssertEqual(result.stateHash, "sha256:d21c2fcc68d4ded098c55755d58491fbf6b1a74a024fbc75a7b23a57d8b092fc")
        // Escaped and literal spellings of the *same* decoded key are duplicates.
        for bad in [#"{"é":0,"\u00e9":1}"#, #"{"a":0,"\u0061":1}"#, #"{"x":"\ud800"}"#, #"{"x":"\udc00"}"#] {
            XCTAssertThrowsError(try replay(capsule, bad))
        }
        let distinctValues = try compile(fixture.replacingOccurrences(of: "oak", with: "é"))
        let refusal = try distinctValues.replay(params: data(#"{"item":"é"}"#), initialState: data(#"{"available":"e\u0301","ready":true,"selected":null,"staged":null}"#))
        XCTAssertEqual(refusal.residual?.reason, "precondition")
        for (state, hash) in [
            (#"{"v":7,"note":"\\u2028"}"#, "sha256:f55c6abf39cae2bd4bca1d8b7c24be45ffd68211c317629fb757f65d0587e17b"),
            (#"{"v":7,"note":"\\u2029"}"#, "sha256:71e6fd2c2eb77f2249328ea72a4a9b7e6a7f9b43a672712d00bac53af6e16d29")
        ] { XCTAssertEqual(try replay(capsule, state).stateHash, hash) }
    }

    func testSafeIntegerTokensAndBooleanTypes() throws {
        // Replace the string slot and all archived values with integer bindings.
        let integer = fixture.replacingOccurrences(of: #""item":"string""#, with: #""item":"integer""#)
            .replacingOccurrences(of: #""oak""#, with: "7")
        let capsule = try compile(integer)
        for token in ["0", "-0", "7", "7.0", "70e-1", "9007199254740991", "-9007199254740991"] {
            _ = try capsule.replay(params: data("{\"item\":" + token + "}"), initialState: data("{}"))
        }
        for token in ["true", "false", "null", "\"7\"", "7.1", "9007199254740992", "-9007199254740992",
                      "9007199254740991.1", "900719925474099099e-2", "7.0000000000000001", "1e-400", "1e400"] {
            XCTAssertThrowsError(try capsule.replay(params: data("{\"item\":" + token + "}"), initialState: data("{}")), token)
        }
        XCTAssertThrowsError(try compile(integer.replacingOccurrences(of: "7", with: "9007199254740991.1")))
        let boolean = fixture.replacingOccurrences(of: #""item":"string""#, with: #""item":"boolean""#)
            .replacingOccurrences(of: #""oak""#, with: "true")
        let boolCapsule = try compile(boolean)
        _ = try boolCapsule.replay(params: data(#"{"item":false}"#), initialState: data("{}"))
        XCTAssertThrowsError(try boolCapsule.replay(params: data(#"{"item":1}"#), initialState: data("{}")))
    }

    // Executable public usage: this file imports CogletSurface, not @testable.
    func testPublicOfflineUsage() throws {
        let archivedTrace = Data(fixture.utf8) // caller's retained successful archive
        let capsule = try SkillCapsule.compile(recorded: archivedTrace)
        let result = try capsule.replay(
            params: Data(#"{"item":"birch"}"#.utf8),
            initialState: Data(#"{"available":"birch","selected":null,"staged":null,"ready":true}"#.utf8))
        XCTAssertEqual(result.status, "completed")
        XCTAssertEqual(result.actions.count, 2)
        XCTAssertNil(result.residual)
        XCTAssertEqual(result.state, Data(#"{"available":"birch","ready":true,"selected":"birch","staged":"birch"}"#.utf8))
    }
}

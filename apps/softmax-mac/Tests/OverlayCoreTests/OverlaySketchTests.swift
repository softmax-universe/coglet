#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation
import XCTest
@testable import SoftmaxOverlay

// S3b native 2D sketch engine tests. Everything outside the `#if canImport(AppKit)` block at the
// bottom is Foundation-only (the model, validator, edits, undo, runtime state machine and
// geometry); the CALayer surface tests run only on macOS.
//
// The two raw-string tables below are ALSO executed by the JS engine tests
// (`apps/softmax-mac/Tests/OverlaySketchJS/draw-engine.test.js` extracts them), so Swift and
// JavaScript are held to the same golden bytes and the same accept/reject decisions.

// GOLDEN-BEGIN
/// Exact `__overlayRun` output of the script in `draw-engine.test.js` ("golden script").
private let goldenScriptOutput = #"""
{"v":1,"marks":[{"id":"m0","part":"p1","k":"stroke","tone":"coral","pts":[[500,500],[2500,1500],[4500,900]],"w":40,"taper":"both","smooth":true},{"id":"m1","part":"p2","k":"rect","tone":"mint","box":[500,3000,3000,1500],"w":30,"fill":"tint"},{"id":"m2","part":"p2","k":"text","tone":"ink","at":[700,3200],"text":"Hello \"q\"","size":400},{"id":"m3","part":"p3","k":"arrow","tone":"ink","pts":[[100,100],[900,900]],"w":40},{"id":"m4","part":"p4","k":"wash","tone":"amber","shape":"ellipse","box":[0,0,5000,5000],"alpha":20},{"id":"m5","part":"p5","k":"graph","tone":"sky","box":[5000,5000,4000,3000],"style":"line","pts":[[0,1],[1,4],[2,2]],"title":"t"},{"id":"m6","part":"p6","k":"timeline","tone":"violet","box":[500,8000,9000,1000],"events":[{"t":0,"label":"a"},{"t":5000,"label":"b"}]}]}
"""#
// GOLDEN-END

// FIXTURES-BEGIN
/// `ok|name|json` must validate; `bad|name|json` must be rejected. No float lexemes here
/// (JS cannot see `5000.0`); those are covered separately in Swift.
private let sketchFixtures = #"""
ok|empty document|{"v":1,"marks":[]}
ok|minimal stroke without ids|{"v":1,"marks":[{"k":"stroke","pts":[[0,0],[10000,10000]],"w":40,"taper":"none","smooth":false}]}
ok|explicit ids parts tone|{"v":1,"marks":[{"id":"m0","part":"p1","k":"line","tone":"mint","pts":[[1,1],[2,2]],"w":1},{"id":"m1","part":"p1","k":"arrow","pts":[[1,1],[2,2]],"w":500}]}
ok|polygon|{"v":1,"marks":[{"k":"polygon","pts":[[0,0],[10,0],[0,10]],"w":0,"fill":"solid"}]}
ok|rect on the canvas edge|{"v":1,"marks":[{"k":"rect","box":[9999,9999,1,1],"w":500,"fill":"none"}]}
ok|ellipse|{"v":1,"marks":[{"k":"ellipse","box":[0,0,10000,10000],"w":0,"fill":"tint"}]}
ok|wash|{"v":1,"marks":[{"k":"wash","shape":"rect","box":[0,0,5,5],"alpha":100}]}
ok|text|{"v":1,"marks":[{"k":"text","at":[0,10000],"text":"hi there","size":2000}]}
ok|graph without title|{"v":1,"marks":[{"k":"graph","box":[0,0,100,100],"style":"bar","pts":[[-1000000,1000000],[1000000,-1000000]]}]}
ok|graph with title|{"v":1,"marks":[{"k":"graph","box":[0,0,100,100],"style":"scatter","pts":[[0,0],[1,1]],"title":"T"}]}
ok|timeline|{"v":1,"marks":[{"k":"timeline","box":[0,0,100,100],"events":[{"t":0,"label":"x"},{"t":10000,"label":"y"}]}]}
ok|two marks in one part|{"v":1,"marks":[{"part":"p1","k":"text","at":[0,0],"text":"a","size":50},{"part":"p1","k":"text","at":[0,0],"text":"b","size":50},{"k":"text","at":[0,0],"text":"c","size":50}]}
bad|unknown kind|{"v":1,"marks":[{"k":"blob"}]}
bad|unknown field|{"v":1,"marks":[{"k":"line","pts":[[1,1],[2,2]],"w":1,"extra":1}]}
bad|missing field|{"v":1,"marks":[{"k":"stroke","pts":[[0,0],[1,1]],"w":40,"taper":"none"}]}
bad|wrong mark id|{"v":1,"marks":[{"id":"m1","k":"line","pts":[[1,1],[2,2]],"w":1}]}
bad|numeric mark id|{"v":1,"marks":[{"id":0,"k":"line","pts":[[1,1],[2,2]],"w":1}]}
bad|skipped part|{"v":1,"marks":[{"part":"p2","k":"line","pts":[[1,1],[2,2]],"w":1}]}
bad|part regression|{"v":1,"marks":[{"part":"p1","k":"line","pts":[[1,1],[2,2]],"w":1},{"part":"p2","k":"line","pts":[[1,1],[2,2]],"w":1},{"part":"p1","k":"line","pts":[[1,1],[2,2]],"w":1}]}
bad|unknown tone|{"v":1,"marks":[{"tone":"red","k":"line","pts":[[1,1],[2,2]],"w":1}]}
bad|negative coordinate|{"v":1,"marks":[{"k":"line","pts":[[-1,1],[2,2]],"w":1}]}
bad|coordinate over canvas|{"v":1,"marks":[{"k":"line","pts":[[1,10001],[2,2]],"w":1}]}
bad|string coordinate|{"v":1,"marks":[{"k":"line","pts":[["1",1],[2,2]],"w":1}]}
bad|fractional coordinate|{"v":1,"marks":[{"k":"line","pts":[[5000.5,1],[2,2]],"w":1}]}
bad|box overflows canvas|{"v":1,"marks":[{"k":"rect","box":[9000,0,2000,10],"w":1,"fill":"none"}]}
bad|box zero width|{"v":1,"marks":[{"k":"rect","box":[0,0,0,10],"w":1,"fill":"none"}]}
bad|stroke single point|{"v":1,"marks":[{"k":"stroke","pts":[[0,0]],"w":40,"taper":"none","smooth":false}]}
bad|stroke width zero|{"v":1,"marks":[{"k":"stroke","pts":[[0,0],[1,1]],"w":0,"taper":"none","smooth":false}]}
bad|stroke width over 500|{"v":1,"marks":[{"k":"stroke","pts":[[0,0],[1,1]],"w":501,"taper":"none","smooth":false}]}
bad|line with three points|{"v":1,"marks":[{"k":"line","pts":[[0,0],[1,1],[2,2]],"w":1}]}
bad|polygon with two points|{"v":1,"marks":[{"k":"polygon","pts":[[0,0],[1,1]],"w":1,"fill":"none"}]}
bad|bad taper|{"v":1,"marks":[{"k":"stroke","pts":[[0,0],[1,1]],"w":40,"taper":"mid","smooth":false}]}
bad|smooth is a string|{"v":1,"marks":[{"k":"stroke","pts":[[0,0],[1,1]],"w":40,"taper":"none","smooth":"false"}]}
bad|bad fill|{"v":1,"marks":[{"k":"rect","box":[0,0,1,1],"w":1,"fill":"hatch"}]}
bad|wash alpha zero|{"v":1,"marks":[{"k":"wash","shape":"rect","box":[0,0,5,5],"alpha":0}]}
bad|wash alpha over 100|{"v":1,"marks":[{"k":"wash","shape":"rect","box":[0,0,5,5],"alpha":101}]}
bad|empty text|{"v":1,"marks":[{"k":"text","at":[0,0],"text":"","size":300}]}
bad|text control character|{"v":1,"marks":[{"k":"text","at":[0,0],"text":"a\u0001b","size":300}]}
bad|text size too small|{"v":1,"marks":[{"k":"text","at":[0,0],"text":"x","size":49}]}
bad|graph single point|{"v":1,"marks":[{"k":"graph","box":[0,0,100,100],"style":"line","pts":[[0,0]]}]}
bad|graph data out of range|{"v":1,"marks":[{"k":"graph","box":[0,0,100,100],"style":"line","pts":[[0,0],[1000001,1]]}]}
bad|graph empty title|{"v":1,"marks":[{"k":"graph","box":[0,0,100,100],"style":"line","pts":[[0,0],[1,1]],"title":""}]}
bad|graph bad style|{"v":1,"marks":[{"k":"graph","box":[0,0,100,100],"style":"pie","pts":[[0,0],[1,1]]}]}
bad|timeline without events|{"v":1,"marks":[{"k":"timeline","box":[0,0,100,100],"events":[]}]}
bad|timeline event extra key|{"v":1,"marks":[{"k":"timeline","box":[0,0,100,100],"events":[{"t":0,"label":"x","c":1}]}]}
bad|timeline t over canvas|{"v":1,"marks":[{"k":"timeline","box":[0,0,100,100],"events":[{"t":10001,"label":"x"}]}]}
bad|wrong version|{"v":2,"marks":[]}
bad|missing version|{"marks":[]}
bad|extra top level key|{"v":1,"marks":[],"extra":true}
bad|marks not an array|{"v":1,"marks":{}}
"""#
// FIXTURES-END

private let sampleSource = """
{"v":1,"marks":[
{"k":"stroke","tone":"coral","pts":[[1000,1000],[3000,1000]],"w":40,"taper":"none","smooth":false},
{"k":"rect","tone":"mint","box":[5000,5000,2000,1000],"w":30,"fill":"none"},
{"k":"text","at":[100,100],"text":"hi","size":300}
]}
"""

@MainActor
private final class FakeSketchSurface: OverlaySketchSurface {
    struct Sync: Equatable {
        var markIDs: [String]
        var revealed: Set<String>
    }

    var syncs: [Sync] = []
    var reveals: [[String]] = []
    var removeAllCount = 0
    var revealDuration: TimeInterval = 0.5

    func sync(marks: [OverlaySketchMark], revealedPartIDs: Set<String>) {
        syncs.append(Sync(markIDs: marks.map(\.id), revealed: revealedPartIDs))
    }

    func reveal(markIDs: [String], animated: Bool) -> TimeInterval {
        reveals.append(markIDs)
        return revealDuration
    }

    func removeAll() {
        removeAllCount += 1
    }
}

@MainActor
final class OverlaySketchTests: XCTestCase {
    // MARK: Helpers

    private func decode(_ source: String) throws -> OverlaySketchDocument {
        try OverlaySketchDocument.decode(source: source)
    }

    private func expectCode<T>(
        _ code: String,
        file: StaticString = #filePath,
        line: UInt = #line,
        _ body: () throws -> T
    ) {
        XCTAssertThrowsError(try body(), file: file, line: line) { error in
            XCTAssertEqual((error as? OverlayError)?.wireCode, code, "unexpected error \(error)", file: file, line: line)
        }
    }

    private func edit(
        _ op: OverlaySketchEditOp,
        part: String? = nil,
        _ params: [OverlaySketchParam] = [],
        marks: OverlaySketchDocument? = nil
    ) -> OverlaySketchEdit {
        OverlaySketchEdit(op: op, targetPart: part, params: params, marks: marks)
    }

    private func makeRuntime(surface: FakeSketchSurface? = nil) throws -> OverlaySketchRuntime {
        let runtime = OverlaySketchRuntime(surface: surface)
        try runtime.load(marksV1: sampleSource)
        return runtime
    }

    private func tableLines(_ table: String) -> [(verdict: String, name: String, json: String)] {
        table.split(separator: "\n").map { line in
            let parts = line.split(separator: "|", maxSplits: 2, omittingEmptySubsequences: false)
            return (String(parts[0]), String(parts[1]), String(parts[2]))
        }
    }

    // MARK: Validation, ids and canonical form

    func testFixtureTableAcceptsAndRejectsExactlyTheSameDocumentsAsTheJSEngine() throws {
        let cases = tableLines(sketchFixtures)
        XCTAssertGreaterThan(cases.count, 40)
        for item in cases {
            switch item.verdict {
            case "ok":
                XCTAssertNoThrow(try decode(item.json), "\(item.name) should validate")
            case "bad":
                XCTAssertThrowsError(try decode(item.json), "\(item.name) should be rejected") { error in
                    XCTAssertTrue(error is OverlayError, "\(item.name): \(error)")
                }
            default:
                XCTFail("bad fixture verdict \(item.verdict)")
            }
        }
    }

    func testSequentialPartAndMarkIDsFromMarksV1() throws {
        let doc = try decode(sampleSource)
        XCTAssertEqual(doc.marks.map(\.id), ["m0", "m1", "m2"])
        XCTAssertEqual(doc.partIDs, ["p1", "p2", "p3"])
        XCTAssertEqual(doc.nextMarkIndex, 3)
        XCTAssertEqual(doc.nextPartIndex, 4)
        XCTAssertEqual(doc.marks[2].tone, .ink)   // default tone

        let grouped = try decode(#"{"v":1,"marks":[{"part":"p1","k":"text","at":[0,0],"text":"a","size":50},{"part":"p1","k":"text","at":[0,0],"text":"b","size":50},{"k":"text","at":[0,0],"text":"c","size":50}]}"#)
        XCTAssertEqual(grouped.marks.map(\.partID), ["p1", "p1", "p2"])
        XCTAssertEqual(grouped.markIDs(inPart: "p1"), ["m0", "m1"])
        XCTAssertEqual(grouped.nextPartIndex, 3)
    }

    func testGoldenScriptOutputRoundTripsByteForByte() throws {
        let doc = try OverlaySketchDocument.decodeScriptOutput(goldenScriptOutput)
        XCTAssertEqual(doc.canonicalJSON(), goldenScriptOutput.trimmingCharacters(in: .whitespacesAndNewlines))
        XCTAssertEqual(doc.marks.count, 7)
        XCTAssertEqual(doc.partIDs, ["p1", "p2", "p3", "p4", "p5", "p6"])
        guard case .text(_, let text, _) = doc.marks[2].content else { return XCTFail("expected text") }
        XCTAssertEqual(text, "Hello \"q\"")
        XCTAssertEqual(try decode(goldenScriptOutput), doc)
        XCTAssertEqual(try OverlaySketchRuntime.decodeScriptOutput(Data(goldenScriptOutput.utf8)), doc)
    }

    func testStrictWireLexicalRulesRejectFloatsDuplicateKeysAndTrailingBytes() {
        expectCode("invalid_argument") { try decode(#"{"v":1,"marks":[{"k":"line","pts":[[5000.0,1],[2,2]],"w":1}]}"#) }
        expectCode("invalid_argument") { try decode(#"{"v":1,"marks":[{"k":"line","pts":[[1e3,1],[2,2]],"w":1}]}"#) }
        expectCode("invalid_argument") { try decode(#"{"v":1,"v":1,"marks":[]}"#) }
        expectCode("invalid_argument") { try decode(#"{"v":1,"marks":[]} x"#) }
        expectCode("invalid_argument") { try decode("") }
        expectCode("invalid_argument") { try decode(String(repeating: " ", count: OverlaySketchLimits.maxSourceLength + 1)) }
        expectCode("invalid_argument") { try decode("[]") }
    }

    func testMarkAndPointBudgetsFailWithResourceExhausted() throws {
        let line = #"{"k":"line","pts":[[0,0],[1,1]],"w":1}"#
        let atCap = "{\"v\":1,\"marks\":[" + Array(repeating: line, count: 2_048).joined(separator: ",") + "]}"
        XCTAssertEqual(try OverlaySketchDocument.decode(data: Data(atCap.utf8)).marks.count, 2_048)

        let over = "{\"v\":1,\"marks\":[" + Array(repeating: line, count: 2_049).joined(separator: ",") + "]}"
        expectCode("resource_exhausted") { try OverlaySketchDocument.decode(data: Data(over.utf8)) }

        let points = (0..<256).map { "[\($0),0]" }.joined(separator: ",")
        let stroke = "{\"k\":\"stroke\",\"pts\":[\(points)],\"w\":40,\"taper\":\"none\",\"smooth\":false}"
        let atPointCap = "{\"v\":1,\"marks\":[" + Array(repeating: stroke, count: 64).joined(separator: ",") + "]}"
        XCTAssertEqual(try OverlaySketchDocument.decode(data: Data(atPointCap.utf8)).totalPointCount, 16_384)
        let overPoints = "{\"v\":1,\"marks\":[" + Array(repeating: stroke, count: 65).joined(separator: ",") + "]}"
        expectCode("resource_exhausted") { try OverlaySketchDocument.decode(data: Data(overPoints.utf8)) }

        expectCode("resource_exhausted") {
            try OverlaySketchDocument.decodeScriptOutput(Data(count: OverlaySketchLimits.maxScriptOutputBytes + 1))
        }
    }

    func testScriptOutputErrorEnvelopeMapsToTypedFailures() {
        func envelope(_ code: String) -> String { "{\"error\":{\"code\":\"\(code)\",\"message\":\"boom\"}}" }
        expectCode("invalid_argument") { try OverlaySketchDocument.decodeScriptOutput(envelope("invalid_argument")) }
        expectCode("resource_exhausted") { try OverlaySketchDocument.decodeScriptOutput(envelope("resource_exhausted")) }
        expectCode("invalid_argument") { try OverlaySketchDocument.decodeScriptOutput(envelope("martian")) }
        XCTAssertThrowsError(try OverlaySketchDocument.decodeScriptOutput(envelope("deadline_exceeded"))) { error in
            XCTAssertEqual(error as? OverlaySketchScriptFailure, .deadlineExceeded("boom"))
        }
        // Extra keys next to `error`, or a malformed envelope, never pass as marks.
        expectCode("invalid_argument") { try OverlaySketchDocument.decodeScriptOutput(#"{"error":{"code":"x","message":"m"},"v":1}"#) }
        expectCode("invalid_argument") { try OverlaySketchDocument.decodeScriptOutput(#"{"error":{"code":"x"}}"#) }
    }

    func testEditParamsParseFromWireAndRejectUnboundedValues() throws {
        let ok = try OverlaySketchParam.parse(wire: OverlayWireValue.parseJSON(
            #"[{"name":"dx","value":-5},{"name":"tone","value":"sky"},{"name":"f","value":true},{"name":"n","value":null}]"#
        ))
        XCTAssertEqual(ok, [.int("dx", -5), .string("tone", "sky"), OverlaySketchParam("f", .bool(true)), OverlaySketchParam("n", .null)])
        expectCode("invalid_argument") { try OverlaySketchParam.parse(wire: OverlayWireValue.parseJSON(#"[{"name":"dx","value":1.5}]"#)) }
        expectCode("invalid_argument") { try OverlaySketchParam.parse(wire: OverlayWireValue.parseJSON(#"[{"name":"dx","value":2147483648}]"#)) }
        expectCode("invalid_argument") { try OverlaySketchParam.parse(wire: OverlayWireValue.parseJSON(#"[{"name":"dx","value":[]}]"#)) }
        expectCode("invalid_argument") { try OverlaySketchParam.parse(wire: OverlayWireValue.parseJSON(#"[{"name":"","value":1}]"#)) }
        expectCode("invalid_argument") { try OverlaySketchParam.parse(wire: OverlayWireValue.parseJSON(#"[{"name":"a","value":1,"x":1}]"#)) }
        let seventeen = "[" + Array(repeating: #"{"name":"a","value":1}"#, count: 17).joined(separator: ",") + "]"
        expectCode("invalid_argument") { try OverlaySketchParam.parse(wire: OverlayWireValue.parseJSON(seventeen)) }
    }

    // MARK: Edits (pure model)

    func testRecolorTargetsOnePartOrEverything() throws {
        var model = OverlaySketchModel()
        model.replace(with: try decode(sampleSource))
        let one = try model.apply(edit(.recolor, part: "p2", [.string("tone", "violet")]))
        XCTAssertEqual(model.document.marks.map(\.tone), [.coral, .violet, .ink])
        XCTAssertEqual(one.partIDs, ["p1", "p2", "p3"])
        XCTAssertEqual(one.undoDepth, 1)
        _ = try model.apply(edit(.recolor, [.string("tone", "grey")]))
        XCTAssertEqual(model.document.marks.map(\.tone), [.grey, .grey, .grey])
        expectCode("invalid_argument") { try model.apply(edit(.recolor, [.string("tone", "pink")])) }
        expectCode("invalid_argument") { try model.apply(edit(.recolor)) }
        expectCode("not_found") { try model.apply(edit(.recolor, part: "p9", [.string("tone", "sky")])) }
        expectCode("invalid_argument") { try model.apply(edit(.recolor, part: "nope", [.string("tone", "sky")])) }
    }

    func testMoveClampsDeltaSoMarksStayOnCanvas() throws {
        var model = OverlaySketchModel()
        model.replace(with: try decode(sampleSource))
        _ = try model.apply(edit(.move, part: "p2", [.int("dx", 9_000), .int("dy", -9_999)]))
        guard case .rect(let box, _, _) = model.document.marks[1].content else { return XCTFail("expected rect") }
        XCTAssertEqual(box, OverlaySketchBox(x: 8_000, y: 0, w: 2_000, h: 1_000))   // dx clamped to 3000, dy to -5000
        expectCode("invalid_argument") { try model.apply(edit(.move, part: "p2")) }
        expectCode("invalid_argument") { try model.apply(edit(.move, part: "p2", [.int("dx", 10_001)])) }
        expectCode("invalid_argument") { try model.apply(edit(.move, part: "p2", [.int("dz", 1)])) }
        expectCode("invalid_argument") { try model.apply(edit(.move, part: "p2", [.int("dx", 1), .int("dx", 2)])) }
        expectCode("invalid_argument") { try model.apply(edit(.move, part: "p2", [.string("dx", "1")])) }
    }

    func testScaleAboutCenterSlidesBackOntoCanvasAndRejectsOverflow() throws {
        var model = OverlaySketchModel()
        model.replace(with: try decode(sampleSource))
        _ = try model.apply(edit(.scale, part: "p2", [.int("factor_milli", 2_000)]))
        guard case .rect(let box, _, _) = model.document.marks[1].content else { return XCTFail("expected rect") }
        XCTAssertEqual(box, OverlaySketchBox(x: 4_000, y: 4_500, w: 4_000, h: 2_000))

        _ = try model.apply(edit(.scale, part: "p1", [.int("factor_milli", 3_000)]))
        guard case .stroke(let pts, let width, _, _) = model.document.marks[0].content else { return XCTFail("expected stroke") }
        XCTAssertEqual(pts, [OverlaySketchPoint(0, 1_000), OverlaySketchPoint(6_000, 1_000)])   // slid right by 1000
        XCTAssertEqual(width, 120)

        let before = model
        expectCode("invalid_argument") { try model.apply(edit(.scale, part: "p2", [.int("factor_milli", 10_000)])) }
        expectCode("invalid_argument") { try model.apply(edit(.scale, part: "p2", [.int("factor_milli", 99)])) }
        expectCode("invalid_argument") { try model.apply(edit(.scale, part: "p2")) }
        XCTAssertEqual(model, before)
    }

    func testEraseKeepsIdsStableAndUndoRestoresTheExactDocument() throws {
        var model = OverlaySketchModel()
        let original = try decode(sampleSource)
        model.replace(with: original)
        model.markRevealed("p1")
        model.markRevealed("p2")
        let result = try model.apply(edit(.erase, part: "p2"))
        XCTAssertEqual(result.partIDs, ["p1", "p3"])
        XCTAssertEqual(result.removedPartIDs, ["p2"])
        XCTAssertFalse(model.revealedParts.contains("p2"))
        expectCode("invalid_argument") { try model.apply(edit(.erase)) }
        expectCode("not_found") { try model.apply(edit(.erase, part: "p2")) }

        let undone = try model.apply(edit(.undo))
        XCTAssertEqual(undone.addedPartIDs, ["p2"])
        XCTAssertEqual(model.document, original)
        XCTAssertEqual(model.revealedParts, ["p1", "p2"])
        expectCode("not_found") { try model.apply(edit(.undo)) }
        expectCode("invalid_argument") { try model.apply(edit(.undo, part: "p1")) }
    }

    func testReverseFlipsDirectionOnlyWhereThereIsOne() throws {
        var model = OverlaySketchModel()
        model.replace(with: try decode(sampleSource))
        _ = try model.apply(edit(.reverse, part: "p1"))
        guard case .stroke(let pts, _, _, _) = model.document.marks[0].content else { return XCTFail("expected stroke") }
        XCTAssertEqual(pts, [OverlaySketchPoint(3_000, 1_000), OverlaySketchPoint(1_000, 1_000)])
        let before = model
        expectCode("invalid_argument") { try model.apply(edit(.reverse, part: "p2")) }
        XCTAssertEqual(model, before)
        _ = try model.apply(edit(.reverse))   // whole sketch: only the stroke qualifies
        guard case .stroke(let back, _, _, _) = model.document.marks[0].content else { return XCTFail("expected stroke") }
        XCTAssertEqual(back, [OverlaySketchPoint(1_000, 1_000), OverlaySketchPoint(3_000, 1_000)])
    }

    func testAddReassignsSequentialIDsAndNeverReusesErasedOnes() throws {
        var model = OverlaySketchModel()
        model.replace(with: try decode(sampleSource))
        _ = try model.apply(edit(.erase, part: "p3"))
        let addition = try decode(#"{"v":1,"marks":[{"k":"line","pts":[[1,1],[2,2]],"w":5},{"part":"p2","k":"line","pts":[[1,1],[2,2]],"w":5}]}"#)
        XCTAssertEqual(addition.partIDs, ["p1", "p2"])
        let result = try model.apply(edit(.add, marks: addition))
        XCTAssertEqual(result.addedPartIDs, ["p4", "p5"])
        XCTAssertEqual(model.document.marks.map(\.id), ["m0", "m1", "m3", "m4"])
        XCTAssertEqual(model.document.partIDs, ["p1", "p2", "p4", "p5"])
        XCTAssertEqual(model.document.markIDs(inPart: "p4"), ["m3"])
        XCTAssertEqual(model.document.markIDs(inPart: "p5"), ["m4"])
        expectCode("invalid_argument") { try model.apply(edit(.add)) }
        expectCode("invalid_argument") { try model.apply(edit(.add, part: "p1", marks: addition)) }
        expectCode("invalid_argument") { try model.apply(edit(.recolor, [.string("tone", "sky")], marks: addition)) }
    }

    func testRedrawReplacesOnePartsMarksInPlaceOrReplaysReveal() throws {
        var model = OverlaySketchModel()
        model.replace(with: try decode(sampleSource))
        for part in ["p1", "p2", "p3"] { model.markRevealed(part) }

        _ = try model.apply(edit(.redraw, part: "p2"))
        XCTAssertEqual(model.revealedParts, ["p1", "p3"])           // replay: p2 hidden again, data unchanged
        XCTAssertEqual(model.document.marks.map(\.id), ["m0", "m1", "m2"])

        let replacement = try decode(#"{"v":1,"marks":[{"k":"ellipse","box":[10,10,20,20],"w":3,"fill":"solid"},{"k":"line","pts":[[1,1],[2,2]],"w":5}]}"#)
        let result = try model.apply(edit(.redraw, part: "p2", marks: replacement))
        XCTAssertEqual(result.partIDs, ["p1", "p2", "p3"])
        XCTAssertEqual(model.document.marks.map(\.id), ["m0", "m3", "m4", "m2"])
        XCTAssertEqual(model.document.marks.map(\.partID), ["p1", "p2", "p2", "p3"])
        expectCode("invalid_argument") { try model.apply(edit(.redraw, marks: replacement)) }

        _ = try model.apply(edit(.redraw))
        XCTAssertTrue(model.revealedParts.isEmpty)
    }

    func testHighlightInsertsAWashBehindTheTargetPart() throws {
        var model = OverlaySketchModel()
        model.replace(with: try decode(sampleSource))
        let result = try model.apply(edit(.highlight, part: "p2"))
        XCTAssertEqual(result.addedPartIDs, ["p4"])
        XCTAssertEqual(model.document.marks.map(\.id), ["m0", "m3", "m1", "m2"])   // wash sits behind p2's rect
        XCTAssertEqual(model.document.marks[1].content, .wash(shape: .rect, box: OverlaySketchBox(x: 4_800, y: 4_800, w: 2_400, h: 1_400), alpha: 28))
        XCTAssertEqual(model.document.marks[1].tone, .amber)

        _ = try model.apply(edit(.highlight, part: "p1", [.string("tone", "mint"), .int("padding", 0)]))
        let wash = model.document.marks[0]
        XCTAssertEqual(wash.tone, .mint)
        XCTAssertEqual(wash.content, .wash(shape: .rect, box: OverlaySketchBox(x: 1_000, y: 1_000, w: 2_000, h: 1), alpha: 28))
        expectCode("invalid_argument") { try model.apply(edit(.highlight)) }
        expectCode("invalid_argument") { try model.apply(edit(.highlight, part: "p1", [.int("padding", 2_001)])) }
    }

    func testUndoIsBoundedTo32EditsAndFailedEditsAreAtomic() throws {
        var model = OverlaySketchModel()
        model.replace(with: try decode(sampleSource))
        for index in 0..<40 {
            _ = try model.apply(edit(.recolor, part: "p1", [.string("tone", index % 2 == 0 ? "sky" : "mint")]))
        }
        XCTAssertEqual(model.undoDepth, 32)

        let snapshot = model
        expectCode("invalid_argument") { try model.apply(edit(.recolor, part: "p1", [.string("tone", "nope")])) }
        expectCode("not_found") { try model.apply(edit(.move, part: "p7", [.int("dx", 1)])) }
        XCTAssertEqual(model, snapshot)   // document, revealed set AND undo stack untouched

        for _ in 0..<32 { _ = try model.apply(edit(.undo)) }
        expectCode("not_found") { try model.apply(edit(.undo)) }
        XCTAssertEqual(model.undoDepth, 0)
    }

    func testAddOverTheMarkCapIsAtomicResourceExhausted() throws {
        let line = #"{"k":"line","pts":[[0,0],[1,1]],"w":1}"#
        let fullJSON = "{\"v\":1,\"marks\":[" + Array(repeating: line, count: 2_048).joined(separator: ",") + "]}"
        let full = try OverlaySketchDocument.decode(data: Data(fullJSON.utf8))
        var model = OverlaySketchModel()
        model.replace(with: full)
        let before = model
        let one = try decode("{\"v\":1,\"marks\":[\(line)]}")
        expectCode("resource_exhausted") { try model.apply(edit(.add, marks: one)) }
        XCTAssertEqual(model, before)
        // Erasing one part then adding one fits again, and ids keep counting up.
        _ = try model.apply(edit(.erase, part: "p1"))
        _ = try model.apply(edit(.add, marks: one))
        XCTAssertEqual(model.document.marks.count, 2_048)
        XCTAssertEqual(model.document.marks.last?.id, "m2048")
        XCTAssertEqual(model.document.marks.last?.partID, "p2049")
    }

    // MARK: Runtime state machine (fake surface)

    func testLoadReturnsPartIDsAndStartsHidden() throws {
        let surface = FakeSketchSurface()
        let runtime = OverlaySketchRuntime(surface: surface)
        XCTAssertEqual(try runtime.load(marksV1: sampleSource), ["p1", "p2", "p3"])
        XCTAssertEqual(surface.syncs.last, FakeSketchSurface.Sync(markIDs: ["m0", "m1", "m2"], revealed: []))
        XCTAssertEqual(runtime.partCount, 3)
        XCTAssertEqual(runtime.markCount, 3)
        XCTAssertFalse(runtime.isFullyRevealed)
        XCTAssertEqual(try runtime.load(scriptOutput: Data(goldenScriptOutput.utf8)).count, 6)
    }

    func testRevealPacesPartByPartAndPauseHoldsAtTheStrokeBoundary() throws {
        let surface = FakeSketchSurface()
        let runtime = try makeRuntime(surface: surface)
        let first = runtime.revealNext()
        XCTAssertEqual(first, OverlaySketchReveal(partID: "p1", markIDs: ["m0"], duration: 0.5))
        runtime.pause()
        XCTAssertTrue(runtime.isPaused)
        XCTAssertNil(runtime.revealNext())
        XCTAssertTrue(runtime.revealAll().isEmpty)
        XCTAssertEqual(surface.reveals, [["m0"]])
        XCTAssertEqual(runtime.revealedPartIDs, ["p1"])   // already-drawn marks stay

        runtime.resume()
        XCTAssertEqual(runtime.revealNext()?.partID, "p2")
        XCTAssertEqual(runtime.revealAll().map(\.partID), ["p3"])
        XCTAssertTrue(runtime.isFullyRevealed)
        XCTAssertNil(runtime.revealNext())
    }

    func testRevealThroughPartAndUnknownPart() throws {
        let runtime = try makeRuntime()
        XCTAssertEqual(try runtime.reveal(throughPart: "p2").map(\.partID), ["p1", "p2"])
        XCTAssertEqual(try runtime.reveal(throughPart: "p2").count, 0)
        expectCode("not_found") { try runtime.reveal(throughPart: "p9") }
        XCTAssertEqual(runtime.revealNext()?.duration, 0)   // no surface: zero animation time
    }

    func testEditResumesPausedSketchAndSyncsTheSurface() throws {
        let surface = FakeSketchSurface()
        let runtime = try makeRuntime(surface: surface)
        runtime.revealAll()
        runtime.pause()
        let result = try runtime.apply(edit(.recolor, part: "p1", [.string("tone", "sky")]))
        XCTAssertFalse(runtime.isPaused)
        XCTAssertEqual(result.undoDepth, 1)
        XCTAssertEqual(runtime.marks[0].tone, .sky)
        XCTAssertEqual(surface.syncs.last?.revealed, ["p1", "p2", "p3"])

        runtime.pause()
        let syncCount = surface.syncs.count
        expectCode("not_found") { try runtime.apply(edit(.erase, part: "p9")) }
        XCTAssertTrue(runtime.isPaused)                 // a failed edit does not resume
        XCTAssertEqual(surface.syncs.count, syncCount)  // nor touch layers

        try runtime.undo()
        XCTAssertEqual(runtime.marks[0].tone, .coral)
        XCTAssertEqual(runtime.undoDepth, 0)
    }

    func testClearResetsIDsUndoAndPaused() throws {
        let surface = FakeSketchSurface()
        let runtime = try makeRuntime(surface: surface)
        try runtime.apply(edit(.erase, part: "p1"))
        runtime.pause()
        runtime.clear()
        XCTAssertEqual(surface.removeAllCount, 1)
        XCTAssertTrue(runtime.partIDs.isEmpty)
        XCTAssertEqual(runtime.undoDepth, 0)
        XCTAssertFalse(runtime.isPaused)
        XCTAssertEqual(runtime.document, .empty)
        XCTAssertEqual(try runtime.load(marksV1: sampleSource), ["p1", "p2", "p3"])   // ids restart
    }

    func testInvalidLoadLeavesTheLiveSketchUntouched() throws {
        let surface = FakeSketchSurface()
        let runtime = try makeRuntime(surface: surface)
        runtime.revealNext()
        let syncCount = surface.syncs.count
        expectCode("invalid_argument") { try runtime.load(marksV1: #"{"v":1,"marks":[{"k":"nope"}]}"#) }
        expectCode("invalid_argument") { try runtime.load(scriptOutput: Data(#"{"error":{"code":"invalid_argument","message":"x"}}"#.utf8)) }
        XCTAssertEqual(runtime.partIDs, ["p1", "p2", "p3"])
        XCTAssertEqual(runtime.revealedPartIDs, ["p1"])
        XCTAssertEqual(surface.syncs.count, syncCount)
    }

    // MARK: Geometry

    func testGeometryMapsMilliCoordinatesForFlippedAndUnflippedHosts() {
        let flipped = OverlaySketchGeometry(size: CGSize(width: 1_000, height: 500), isHostFlipped: true)
        XCTAssertEqual(flipped.unit, 0.05, accuracy: 1e-9)
        XCTAssertEqual(flipped.rect(OverlaySketchBox(x: 1_000, y: 2_000, w: 2_000, h: 4_000)), CGRect(x: 100, y: 100, width: 200, height: 200))
        XCTAssertEqual(flipped.point(OverlaySketchPoint(5_000, 0)), CGPoint(x: 500, y: 0))
        XCTAssertEqual(flipped.frame(topLeft: CGPoint(x: 10, y: 20), size: CGSize(width: 30, height: 40)), CGRect(x: 10, y: 20, width: 30, height: 40))

        let bottomLeft = OverlaySketchGeometry(size: CGSize(width: 1_000, height: 500), isHostFlipped: false)
        XCTAssertEqual(bottomLeft.rect(OverlaySketchBox(x: 1_000, y: 2_000, w: 2_000, h: 4_000)), CGRect(x: 100, y: 200, width: 200, height: 200))
        XCTAssertEqual(bottomLeft.point(OverlaySketchPoint(5_000, 0)), CGPoint(x: 500, y: 500))
        XCTAssertEqual(bottomLeft.frame(topLeft: CGPoint(x: 10, y: 20), size: CGSize(width: 30, height: 40)), CGRect(x: 10, y: 440, width: 30, height: 40))
    }

    func testRevealDurationIsBoundedAndTracksStrokeLength() throws {
        let geometry = OverlaySketchGeometry(size: CGSize(width: 1_000, height: 1_000))
        let doc = try decode(#"{"v":1,"marks":[{"k":"stroke","pts":[[0,0],[100,0]],"w":40,"taper":"none","smooth":false},{"k":"stroke","pts":[[0,0],[10000,10000]],"w":40,"taper":"none","smooth":false},{"k":"graph","box":[0,0,100,100],"style":"line","pts":[[0,0],[1,1]]}]}"#)
        XCTAssertEqual(geometry.revealDuration(of: doc.marks[0]), 0.18, accuracy: 1e-9)
        XCTAssertEqual(geometry.revealDuration(of: doc.marks[1]), 0.9, accuracy: 1e-9)
        XCTAssertEqual(geometry.revealDuration(of: doc.marks[2]), 0.8, accuracy: 1e-9)
    }

    func testTaperedOutlineNarrowsAtTheEndsAndSmoothingKeepsEndpoints() {
        let line = [CGPoint(x: 0, y: 0), CGPoint(x: 100, y: 0)]
        let center = OverlaySketchOutline.resample(line, smooth: false, perSegment: 8)
        XCTAssertEqual(center.count, 9)
        let polygon = OverlaySketchOutline.taperedPolygon(centerline: center, halfWidth: 10, taper: .both)
        XCTAssertEqual(polygon.count, 18)
        XCTAssertEqual(polygon[0].y, 0, accuracy: 1e-9)       // tip
        XCTAssertEqual(polygon[4].y, 10, accuracy: 1e-9)      // full width mid-stroke (left side)
        XCTAssertEqual(polygon[17 - 4].y, -10, accuracy: 1e-9)  // right side mirrors
        XCTAssertEqual(polygon[8].y, 0, accuracy: 1e-9)       // tip at the far end

        let startOnly = OverlaySketchOutline.taperedPolygon(centerline: center, halfWidth: 10, taper: .start)
        XCTAssertEqual(startOnly[8].y, 10, accuracy: 1e-9)    // blunt end keeps full width
        XCTAssertEqual(OverlaySketchOutline.taperFactor(0.5, taper: OverlaySketchTaper.none), 1)
        XCTAssertEqual(OverlaySketchOutline.taperedPolygon(centerline: [CGPoint(x: 5, y: 5), CGPoint(x: 5, y: 5)], halfWidth: 4, taper: .both).count, 4)

        let curve = [CGPoint(x: 0, y: 0), CGPoint(x: 50, y: 40), CGPoint(x: 100, y: 0)]
        let smooth = OverlaySketchOutline.resample(curve, smooth: true, perSegment: 6)
        XCTAssertEqual(smooth.count, 13)
        XCTAssertEqual(smooth.first, curve.first)
        XCTAssertEqual(smooth.last, curve.last)
        XCTAssertEqual(smooth[6].x, 50, accuracy: 1e-9)       // passes through the interior control point
    }
}

// MARK: - CALayer surface (macOS only; not executable on Linux)

#if canImport(AppKit) && canImport(QuartzCore)
import AppKit
import QuartzCore

@MainActor
final class OverlaySketchLayerTests: XCTestCase {
    private let canvas = CGSize(width: 800, height: 600)

    private func runtime(reduceMotion: Bool = false) -> OverlaySketchRuntime {
        OverlaySketchRuntime.layerBacked(canvasSize: canvas, isHostFlipped: true, reduceMotion: { reduceMotion })
    }

    func testEveryKindBuildsOneHiddenNamedLayerAndRevealShowsIt() throws {
        let rt = runtime()
        let parts = try rt.load(scriptOutput: Data(goldenScriptOutput.utf8))
        XCTAssertEqual(parts.count, 6)
        let surface = try XCTUnwrap(rt.layerSurface)
        XCTAssertEqual(surface.markLayerIDs.sorted(), ["m0", "m1", "m2", "m3", "m4", "m5", "m6"])
        XCTAssertEqual(rt.rootLayer?.sublayers?.count, 7)
        for id in surface.markLayerIDs { XCTAssertEqual(surface.markLayer(for: id)?.isHidden, true, id) }

        let reveal = try XCTUnwrap(rt.revealNext())
        XCTAssertEqual(reveal.partID, "p1")
        XCTAssertGreaterThan(reveal.duration, 0)
        XCTAssertEqual(surface.markLayer(for: "m0")?.isHidden, false)
        XCTAssertEqual(surface.markLayer(for: "m1")?.isHidden, true)
        XCTAssertNotNil(surface.markLayer(for: "m0")?.mask, "tapered strokes reveal through a stroke mask")

        rt.revealAll()
        for id in surface.markLayerIDs { XCTAssertEqual(surface.markLayer(for: id)?.isHidden, false, id) }
        XCTAssertTrue(surface.markLayer(for: "m2")?.sublayers?.contains { $0 is CATextLayer } ?? false)
    }

    func testReduceMotionRevealsInstantlyWithHighContrastColors() throws {
        let rt = runtime(reduceMotion: true)
        try rt.load(marksV1: #"{"v":1,"marks":[{"tone":"mint","k":"line","pts":[[0,0],[1000,1000]],"w":40}]}"#)
        let reveal = try XCTUnwrap(rt.revealNext())
        XCTAssertEqual(reveal.duration, 0)
        let surface = try XCTUnwrap(rt.layerSurface)
        let stroke = try XCTUnwrap(surface.markLayer(for: "m0")?.sublayers?.first as? CAShapeLayer)
        let expected = OverlayToneToken.mint.highContrastColor.cgColor
        XCTAssertEqual(stroke.strokeColor?.alpha, expected.alpha)
        XCTAssertEqual(stroke.strokeColor?.components, expected.components)
        XCTAssertNil(stroke.animation(forKey: "sketch.reveal"))
    }

    func testEditsRebuildOnlyChangedLayersAndUndoRestoresThem() throws {
        let rt = runtime(reduceMotion: true)
        try rt.load(marksV1: #"{"v":1,"marks":[{"k":"line","pts":[[0,0],[1000,1000]],"w":40},{"k":"line","pts":[[0,0],[2000,2000]],"w":40}]}"#)
        rt.revealAll()
        let surface = try XCTUnwrap(rt.layerSurface)
        let untouched = surface.markLayer(for: "m1")
        let changed = surface.markLayer(for: "m0")

        try rt.apply(OverlaySketchEdit(op: .recolor, targetPart: "p1", params: [.string("tone", "coral")]))
        XCTAssertTrue(surface.markLayer(for: "m1") === untouched)
        XCTAssertFalse(surface.markLayer(for: "m0") === changed)
        XCTAssertEqual(surface.markLayer(for: "m0")?.isHidden, false)

        try rt.apply(OverlaySketchEdit(op: .erase, targetPart: "p2"))
        XCTAssertEqual(surface.markLayerIDs, ["m0"])
        XCTAssertEqual(rt.rootLayer?.sublayers?.count, 1)

        try rt.undo()
        XCTAssertEqual(surface.markLayerIDs, ["m0", "m1"])
        XCTAssertEqual(surface.markLayer(for: "m1")?.isHidden, false)

        let before = surface.markLayerIDs
        XCTAssertThrowsError(try rt.apply(OverlaySketchEdit(op: .erase, targetPart: "p9")))
        XCTAssertEqual(surface.markLayerIDs, before)
    }

    func testRedrawHidesThePartAgainAndClearRemovesEveryLayer() throws {
        let rt = runtime(reduceMotion: true)
        try rt.load(marksV1: #"{"v":1,"marks":[{"k":"line","pts":[[0,0],[1000,1000]],"w":40}]}"#)
        rt.revealAll()
        let surface = try XCTUnwrap(rt.layerSurface)
        try rt.apply(OverlaySketchEdit(op: .redraw, targetPart: "p1"))
        XCTAssertEqual(surface.markLayer(for: "m0")?.isHidden, true)
        XCTAssertEqual(rt.revealNext()?.partID, "p1")
        XCTAssertEqual(surface.markLayer(for: "m0")?.isHidden, false)
        rt.clear()
        XCTAssertTrue(surface.markLayerIDs.isEmpty)
        XCTAssertTrue(rt.rootLayer?.sublayers?.isEmpty ?? true)
    }

    func testResizeRebuildsLayersAtTheNewCanvasSize() throws {
        let rt = runtime(reduceMotion: true)
        try rt.load(marksV1: #"{"v":1,"marks":[{"k":"rect","box":[0,0,10000,10000],"w":10,"fill":"none"}]}"#)
        rt.revealAll()
        let surface = try XCTUnwrap(rt.layerSurface)
        surface.resize(to: CGSize(width: 400, height: 300))
        rt.refresh()
        XCTAssertEqual(rt.rootLayer?.bounds.size, CGSize(width: 400, height: 300))
        let stroke = try XCTUnwrap(surface.markLayer(for: "m0")?.sublayers?.first as? CAShapeLayer)
        XCTAssertEqual(stroke.path?.boundingBoxOfPath.width ?? 0, 400, accuracy: 0.5)
    }
}
#endif

import Foundation
import XCTest
@testable import CogletSurface

final class RecordedChoiceTests: XCTestCase {
    // Literal result_json format from crates/coglet-llm/src/decide.rs. These are
    // offline test fixtures, not live provider responses or calibration evidence.
    private let fixture = #"{"answers":{"move":{"kind":"choice","choice":"hold","probabilities":{"advance":200000,"hold":800000},"confidence":800000}},"usage":{"input_tokens":7,"cost_microunits":0}}"#
    private func menu() throws -> LegalMenu<Int> {
        try LegalMenu([DecisionCandidate(label: "advance", value: 11), DecisionCandidate(label: "hold", value: 22)])
    }
    private func route(_ json: String, threshold: Int = 800_000, question: String = "move") throws -> DecisionRoute<Int> {
        try DecisionRouter(thresholdMillionths: threshold).routeRecordedChoice(
            .success(Data(json.utf8)), question: question, menu: menu())
    }
    private func changed(_ old: String, _ new: String) -> String {
        fixture.replacingOccurrences(of: old, with: new)
    }

    func testOfflineRecordedUsageReplayAndUnchangedInputs() throws {
        final class Action { var calls = 0 }
        let advance = Action(), hold = Action()
        let menu = try LegalMenu([DecisionCandidate(label: "advance", value: advance), DecisionCandidate(label: "hold", value: hold)])
        let bytes = Data(fixture.utf8), original = bytes
        let router = try DecisionRouter(thresholdMillionths: 800_000)
        for _ in 0..<3 {
            switch router.routeRecordedChoice(.success(bytes), question: "move", menu: menu) {
            case .act(let candidate):
                XCTAssertTrue(candidate.value === hold)
                XCTAssertEqual(candidate.label, "hold")
                // No execution: caller must recheck freshness/legality/grants here.
            default: XCTFail("expected original legal candidate")
            }
        }
        XCTAssertEqual(bytes, original)
        XCTAssertTrue(menu.candidates[0].value === advance)
        XCTAssertTrue(menu.candidates[1].value === hold)
        XCTAssertEqual(advance.calls + hold.calls, 0)
    }

    func testThresholdEqualityAndConfidenceIndependentOfProbability() throws {
        XCTAssertEqual(try route(fixture), .act(try menu().candidates[1]))
        XCTAssertEqual(try route(fixture, threshold: 800_001), .escalate(.lowConfidence))
        XCTAssertEqual(try route(changed("\"confidence\":800000", "\"confidence\":0"), threshold: 0), .act(try menu().candidates[1]))
        XCTAssertEqual(try route(changed("\"confidence\":800000", "\"confidence\":1000000"), threshold: 1_000_000), .act(try menu().candidates[1]))
        // Host does not require chosen option to be the argmax or nonzero.
        XCTAssertEqual(try route(changed("\"advance\":200000,\"hold\":800000", "\"advance\":1000000,\"hold\":0")), .act(try menu().candidates[1]))
    }

    func testNoProviderFloatNormalizationOrQuantization() throws {
        for bad in ["0.8", "800000.0", "8e5", "true", "null", "\"800000\"", "-0", "-1", "1000001", "18446744073709551616", "NaN", "Infinity", "-Infinity"] {
            XCTAssertEqual(try route(changed("\"confidence\":800000", "\"confidence\":\(bad)")), .fallback(.malformedResult), bad)
            XCTAssertEqual(try route(changed("\"hold\":800000", "\"hold\":\(bad)")), .fallback(.malformedResult), bad)
        }
        for bad in ["799999", "800001", "0"] {
            XCTAssertEqual(try route(changed("\"hold\":800000", "\"hold\":\(bad)")), .fallback(.malformedResult))
        }
        // Host-quantized three-way distribution sums exactly; thirds rounded
        // independently to 333333 do NOT sum to one and must never be repaired.
        let menu = try LegalMenu((0..<3).map { DecisionCandidate(label: "m\($0)", value: $0) })
        let router = try DecisionRouter(thresholdMillionths: 0)
        let json = #"{"answers":{"move":{"kind":"choice","choice":"m2","probabilities":{"m0":333333,"m1":333333,"m2":333334},"confidence":333333}},"usage":{"input_tokens":0,"cost_microunits":0}}"#
        XCTAssertEqual(router.routeRecordedChoice(.success(Data(json.utf8)), question: "move", menu: menu), .act(menu.candidates[2]))
        XCTAssertEqual(router.routeRecordedChoice(.success(Data(json.replacingOccurrences(of: "333334", with: "333333").utf8)), question: "move", menu: menu), .fallback(.malformedResult))
    }

    func testWrongMissingKindsFieldsAndAnswerSets() throws {
        let invalid = [
            changed("\"kind\":\"choice\",", ""), changed("\"choice\"", "\"score\""),
            changed("\"kind\":\"choice\"", "\"kind\":\"noul\""),
            changed("\"choice\":\"hold\",", ""), changed(",\"confidence\":800000", ""),
            changed("\"move\":{", "\"other\":{"), changed("\"answers\":{", "\"answers\":{\"extra\":{},"),
            changed("\"move\":{", "\"move\":{},\"move\":{"),
            changed("\"kind\":", "\"kind\":\"choice\",\"kind\":"),
            changed("\"hold\":800000", "\"hold\":800000,\"hold\":0"),
            changed("\"hold\":800000", #""hold":800000,"\u0068old":0"#),
            changed("\"advance\":200000,", ""),
            changed("\"advance\":200000", "\"unknown\":200000"),
            changed("\"hold\":800000", "\"hold\":800000,\"unknown\":0"),
            changed("\"usage\":{\"input_tokens\":7,\"cost_microunits\":0}", "\"usage\":{}"),
            changed("\"input_tokens\":7", "\"input_tokens\":-1"),
            changed("\"cost_microunits\":0", "\"cost_microunits\":0.0"),
            changed("\"confidence\":800000", "\"confidence\":800000,\"extra\":0"),
            #"{"answers":{},"usage":{"input_tokens":0,"cost_microunits":0}}"#,
            "{}", "null", "[]", fixture + "x", fixture + fixture,
        ]
        for json in invalid { XCTAssertEqual(try route(json), .fallback(.malformedResult), json) }
        XCTAssertEqual(try route(fixture, question: ""), .fallback(.malformedResult))
        XCTAssertEqual(try route(fixture, question: String(repeating: "q", count: 257)), .fallback(.malformedResult))
        XCTAssertEqual(try route(changed("\"input_tokens\":7", "\"input_tokens\":18446744073709551615")), .act(try menu().candidates[1]))
    }

    func testUnofferedChoiceBackendAndMalformedPrecedence() throws {
        enum Failure: Error { case backend }
        let router = try DecisionRouter(thresholdMillionths: 1_000_000)
        XCTAssertEqual(router.routeRecordedChoice(.failure(Failure.backend), question: "move", menu: try menu()), .fallback(.backendError))
        XCTAssertEqual(try route(changed("\"choice\":\"hold\"", "\"choice\":\"invented\"")), .fallback(.unofferedChoice))
        XCTAssertEqual(try route(changed("\"choice\":\"hold\"", "\"choice\":\"invented\"").replacingOccurrences(of: "200000", with: "0")), .fallback(.malformedResult))
    }

    func testUnicodeByteLabelsAndDuplicateMenuValidation() throws {
        let composed = "\u{e9}", decomposed = "e\u{301}"
        let menu = try LegalMenu([DecisionCandidate(label: composed, value: 1), DecisionCandidate(label: decomposed, value: 2)])
        let json = #"{"answers":{"m":{"kind":"choice","choice":"e\u0301","probabilities":{"\u00e9":0,"e\u0301":1000000},"confidence":1000000}},"usage":{"input_tokens":0,"cost_microunits":0}}"#
        let router = try DecisionRouter(thresholdMillionths: 1_000_000)
        XCTAssertEqual(router.routeRecordedChoice(.success(Data(json.utf8)), question: "m", menu: menu), .act(menu.candidates[1]))
        let other = try LegalMenu([DecisionCandidate(label: composed, value: 1), DecisionCandidate(label: "other", value: 2)])
        XCTAssertEqual(router.routeRecordedChoice(.success(Data(json.utf8)), question: "m", menu: other), .fallback(.malformedResult))
        XCTAssertThrowsError(try LegalMenu([DecisionCandidate(label: composed, value: 1), DecisionCandidate(label: composed, value: 2)]))
        let longest = String(repeating: "é", count: 512)
        XCTAssertNoThrow(try LegalMenu([DecisionCandidate(label: longest, value: 1), DecisionCandidate(label: "b", value: 2)]))
        XCTAssertThrowsError(try LegalMenu([DecisionCandidate(label: longest + "x", value: 1), DecisionCandidate(label: "b", value: 2)]))
    }

    func test255OptionsCompleteZeroEntriesAndNoCallbacks() throws {
        var calls = 0
        let menu = try LegalMenu((0..<255).map { n in DecisionCandidate<() -> Void>(label: "m\(n)", value: { calls += 1 }) })
        let distribution = (0..<255).map { "\"m\($0)\":\($0 == 254 ? 1_000_000 : 0)" }.joined(separator: ",")
        let json = "{\"answers\":{\"m\":{\"kind\":\"choice\",\"choice\":\"m254\",\"probabilities\":{\(distribution)},\"confidence\":1000000}},\"usage\":{\"input_tokens\":0,\"cost_microunits\":0}}"
        let router = try DecisionRouter(thresholdMillionths: 1_000_000)
        guard case .act(let candidate) = router.routeRecordedChoice(.success(Data(json.utf8)), question: "m", menu: menu) else { return XCTFail("maximum menu refused") }
        XCTAssertEqual(candidate.label, "m254")
        _ = router.routeRecordedChoice(.success(Data(json.replacingOccurrences(of: "\"confidence\":1000000", with: "\"confidence\":0").utf8)), question: "m", menu: menu)
        _ = router.routeRecordedChoice(.success(Data("{}".utf8)), question: "m", menu: menu)
        XCTAssertEqual(calls, 0)
        XCTAssertThrowsError(try LegalMenu((0..<256).map { DecisionCandidate(label: "m\($0)", value: $0) }))
    }

    func testMalformedUTF8SizeAndDepthAreRefused() throws {
        let router = try DecisionRouter(thresholdMillionths: 0)
        for data in [Data([0xff]), Data(repeating: 32, count: 1_048_577), Data((String(repeating: "[", count: 258) + "0" + String(repeating: "]", count: 258)).utf8)] {
            XCTAssertEqual(router.routeRecordedChoice(.success(data), question: "move", menu: try menu()), .fallback(.malformedResult))
        }
    }
}

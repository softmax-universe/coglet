import Foundation
import XCTest
import CogletSurface

final class RecordedNoulTests: XCTestCase {
    // Exact shape and sorted field order emitted by decide.rs result_json +
    // serde_json::to_vec: integer millionths, answers + usage, no request ID.
    private func record(_ answer: String = #"{"kind":"noul","noul":800000}"#,
                        name: String = "screen") -> Data {
        Data("{\"answers\":{\"\(name)\":\(answer)},\"usage\":{\"cost_microunits\":3,\"input_tokens\":12}}".utf8)
    }
    private func refusal(_ bytes: Data, question: String = "screen",
                         file: StaticString = #filePath, line: UInt = #line) throws {
        let original = bytes
        XCTAssertThrowsError(try RecordedNoul.decode(bytes, question: question), file: file, line: line)
        let policy = try NoulScreen(thresholdMillionths: 0)
        XCTAssertEqual(RecordedNoul.screen(.success(bytes), question: question, policy: policy),
                       .fallback(.malformedResult), file: file, line: line)
        XCTAssertEqual(bytes, original, file: file, line: line)
    }

    func testHostSerializerShapeAndExistingPolicy() throws {
        let bytes = record()
        XCTAssertEqual(try RecordedNoul.decode(bytes, question: "screen"), .noul(trueMillionths: 800000))
        for (raw, threshold, proceed) in [(0, 0, true), (1000000, 1000000, true),
                                         (800000, 800000, true), (799999, 800000, false),
                                         (1000, 900000, false), (500000, 500000, true),
                                         (500000, 500001, false)] {
            let policy = try NoulScreen(thresholdMillionths: threshold)
            let data = record("{\"kind\":\"noul\",\"noul\":\(raw)}")
            let p = try DecisionProbability(millionths: raw)
            XCTAssertEqual(RecordedNoul.screen(.success(data), question: "screen", policy: policy),
                           proceed ? .proceed(p) : .skip(p))
        }
        XCTAssertEqual(bytes, record())
    }

    func testBackendFailureAndMissingQuestion() throws {
        struct BackendFailure: Error {}
        XCTAssertEqual(RecordedNoul.screen(.failure(BackendFailure()), question: "screen",
                                         policy: try NoulScreen(thresholdMillionths: 0)),
                       .fallback(.backendError))
        try refusal(record(), question: "absent")
        try refusal(Data(#"{"answers":{},"usage":{"cost_microunits":0,"input_tokens":0}}"#.utf8))
    }

    func testSelectedAnswerIsStrictAndAtomic() throws {
        for answer in [#"{}"#, #"null"#, #"[]"#, #"true"#,
                       #"{"kind":"choice","noul":800000}"#,
                       #"{"kind":"score","noul":800000}"#,
                       #"{"kind":"noul"}"#, #"{"noul":800000}"#,
                       #"{"kind":"noul","noul":800000,"confidence":800000}"#,
                       #"{"kind":true,"noul":800000}"#] {
            try refusal(record(answer))
        }
        for number in ["true", "false", "null", "\"800000\"", "800000.0", "8e5", "-0", "-1",
                       "1000001", "NaN", "Infinity", "1e999", "18446744073709551616", "01"] {
            try refusal(record("{\"kind\":\"noul\",\"noul\":\(number)}"))
        }
    }

    func testDuplicateKeysIncludingEscapesAndUnselectedObjects() throws {
        for text in [
            #"{"answers":{"screen":{"kind":"noul","noul":1,"noul":900000}},"usage":{"input_tokens":0,"cost_microunits":0}}"#,
            #"{"answers":{"screen":{"kind":"noul","noul":1,"no\u0075l":900000}},"usage":{"input_tokens":0,"cost_microunits":0}}"#,
            #"{"answers":{"screen":{"kind":"noul","noul":1},"screen":{"kind":"noul","noul":2}},"usage":{"input_tokens":0,"cost_microunits":0}}"#,
            #"{"answers":{},"answers":{"screen":{"kind":"noul","noul":1}},"usage":{"input_tokens":0,"cost_microunits":0}}"#,
            #"{"answers":{"screen":{"kind":"noul","noul":1},"other":{"a":1,"a":2}},"usage":{"input_tokens":0,"cost_microunits":0}}"#,
            #"{"answers":{"screen":{"kind":"noul","noul":1}},"usage":{"input_tokens":0,"input_tokens":1,"cost_microunits":0}}"#
        ] { try refusal(Data(text.utf8)) }
    }

    func testExactUTF8QuestionIdentityWithoutCanonicalEquivalence() throws {
        // These names compare equal as Swift String, but host map keys are distinct.
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        XCTAssertEqual(composed, decomposed)
        let data = Data("{\"answers\":{\"\(composed)\":{\"kind\":\"noul\",\"noul\":1},\"\(decomposed)\":{\"kind\":\"noul\",\"noul\":2}},\"usage\":{\"input_tokens\":0,\"cost_microunits\":0}}".utf8)
        XCTAssertEqual(try RecordedNoul.decode(data, question: composed), .noul(trueMillionths: 1))
        XCTAssertEqual(try RecordedNoul.decode(data, question: decomposed), .noul(trueMillionths: 2))
        try refusal(record(name: composed), question: decomposed)
        XCTAssertEqual(try RecordedNoul.decode(record(name: #"\u0073creen"#), question: "screen"),
                       .noul(trueMillionths: 800000))
    }

    func testFramingUTF8AndEnvelopeRefusals() throws {
        for text in ["{}", "[]", "null", "true", "", " ",
                     #"{"answers":{},"usage":{}}"#,
                     #"{"answers":[],"usage":{"input_tokens":0,"cost_microunits":0}}"#,
                     #"{"answers":{},"usage":{"input_tokens":true,"cost_microunits":0}}"#,
                     #"{"answers":{},"usage":{"input_tokens":1.0,"cost_microunits":0}}"#,
                     #"{"answers":{},"usage":{"input_tokens":0,"cost_microunits":-1}}"#,
                     #"{"answers":{},"usage":{"input_tokens":0,"cost_microunits":0},"id":"invented"}"#] {
            try refusal(Data(text.utf8))
        }
        try refusal(record() + Data("{}".utf8))
        try refusal(record() + Data([0]))
        try refusal(Data(record().dropLast()))
        try refusal(record(name: #"\uD800"#))
        try refusal(record(name: #"bad\q"#))
        try refusal(record(name: "bad\nlabel"))
        try refusal(Data([0xff]) + record())
        try refusal(record(name: ""))
        XCTAssertEqual(try RecordedNoul.decode(Data(" \n".utf8) + record() + Data("\t\r".utf8), question: "screen"),
                       .noul(trueMillionths: 800000))
        let maxUsage = Data(#"{"answers":{"screen":{"kind":"noul","noul":0}},"usage":{"cost_microunits":18446744073709551615,"input_tokens":18446744073709551615}}"#.utf8)
        XCTAssertEqual(try RecordedNoul.decode(maxUsage, question: "screen"), .noul(trueMillionths: 0))
    }

    func testBoundsBeforeSelection() throws {
        let valid = record()
        let atLimit = valid + Data(repeating: 32, count: RecordedNoul.maximumBytes - valid.count)
        XCTAssertEqual(try RecordedNoul.decode(atLimit, question: "screen"), .noul(trueMillionths: 800000))
        try refusal(atLimit + Data([32]))
        let label = String(repeating: "a", count: 1024)
        XCTAssertEqual(try RecordedNoul.decode(record(name: label), question: label), .noul(trueMillionths: 800000))
        try refusal(record(name: label + "a"), question: label + "a")
        try refusal(record(name: String(repeating: "é", count: 513)))
        try refusal(record(), question: "")
        try refusal(record(name: String(repeating: #"\u0061"#, count: 1025)))
        let tooMany = (0...255).map { "\"q\($0)\":{\"kind\":\"noul\",\"noul\":0}" }.joined(separator: ",")
        try refusal(Data("{\"answers\":{\(tooMany)},\"usage\":{\"input_tokens\":0,\"cost_microunits\":0}}".utf8), question: "q0")
        try refusal(record(String(repeating: "[", count: 17) + "0" + String(repeating: "]", count: 17)))
        try refusal(record("[" + Array(repeating: "{}", count: 1024).joined(separator: ",") + "]"))
        try refusal(record("[" + Array(repeating: "0", count: 8192).joined(separator: ",") + "]"))
    }

    func testMixedHostResultsSelectOnlyNamedNoul() throws {
        let data = Data(#"{"answers":{"a":{"choice":"x","confidence":900000,"kind":"choice","probabilities":{"x":900000,"y":100000}},"screen":{"kind":"noul","noul":800000},"z":{"confidence":1000000,"kind":"score","probabilities":{"high":1000000,"low":0},"score":1}},"usage":{"cost_microunits":3,"input_tokens":12}}"#.utf8)
        XCTAssertEqual(try RecordedNoul.decode(data, question: "screen"), .noul(trueMillionths: 800000))
        try refusal(data, question: "a")
        try refusal(data, question: "z")
    }

    // Public offline example in RecordedNoul.md. This exercises the actual public
    // decoder + existing policy path, not a hand-constructed DecisionAnswer.
    func testOfflineExample() throws {
        let bytes = Data(#"{"answers":{"needs_reasoning":{"kind":"noul","noul":800000}},"usage":{"cost_microunits":3,"input_tokens":12}}"#.utf8)
        let policy = try NoulScreen(thresholdMillionths: 800000)
        let result = RecordedNoul.screen(.success(bytes), question: "needs_reasoning", policy: policy)
        let recommendation: String
        switch result {
        case .proceed: recommendation = "proceed"
        case .skip: recommendation = "skip"
        case .fallback: recommendation = "fallback"
        }
        XCTAssertEqual(recommendation, "proceed")
    }
}

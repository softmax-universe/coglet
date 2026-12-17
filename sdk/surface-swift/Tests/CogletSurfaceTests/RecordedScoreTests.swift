import Foundation
import XCTest
import CogletSurface

final class RecordedScoreTests: XCTestCase {
    private let valid = #"{"answers":{"attention":{"kind":"score","score":1,"probabilities":{"low":1000000,"high":0},"confidence":800000},"other":{"kind":"noul","noul":500000}},"usage":{"input_tokens":12,"cost_microunits":0}}"#

    private func levels() throws -> OrderedScore<String> {
        try OrderedScore([ScoreLevel(label: "low", value: "keep"), ScoreLevel(label: "high", value: "review")])
    }
    private func route(_ json: String, question: String = "attention", threshold: Int = 800_000) throws -> ScoreRoute<String> {
        try ScoreRouter(thresholdMillionths: threshold).routeRecorded(.success(Data(json.utf8)),
            question: question, levels: levels())
    }
    private func selected<T>(_ route: ScoreRoute<T>, file: StaticString = #filePath, line: UInt = #line) throws -> ValidatedScore<T> {
        guard case .selected(let value) = route else {
            XCTFail("expected selection", file: file, line: line)
            throw Failure.test
        }
        return value
    }
    private enum Failure: Error { case test }

    func testHostShapedResultUsesOrdinalNotArgmaxAndPreservesInputs() throws {
        let data = Data(valid.utf8), original = data
        final class Token {}
        let low = Token(), high = Token()
        let levels = try OrderedScore([ScoreLevel(label: "low", value: low), ScoreLevel(label: "high", value: high)])
        let result = try selected(ScoreRouter(thresholdMillionths: 800_000).routeRecorded(.success(data),
            question: "attention", levels: levels))
        XCTAssertEqual(result.ordinal, 1)
        XCTAssertTrue(result.level.value === high)
        XCTAssertEqual(result.probabilities.map(\.millionths), [1_000_000, 0])
        XCTAssertEqual(result.confidence.millionths, 800_000)
        XCTAssertEqual(data, original)
        XCTAssertTrue(levels.levels[0].value === low)
    }

    func testConfidenceEqualityEndpointsAndLowConfidence() throws {
        XCTAssertEqual(try selected(route(valid)).level.value, "review")
        XCTAssertEqual(try route(valid, threshold: 800_001), .fallback(.lowConfidence))
        for endpoint in [0, 1_000_000] {
            let json = valid.replacingOccurrences(of: "800000", with: String(endpoint))
            XCTAssertEqual(try selected(route(json, threshold: endpoint)).confidence.millionths, endpoint)
        }
        XCTAssertEqual(try route(valid, question: "missing"), .fallback(.malformedResult))
    }

    func testTwoAnd255LevelsAndDistributionOrder() throws {
        for count in [2, 255] {
            let levels = try OrderedScore((0..<count).map { ScoreLevel(label: "L\($0)", value: $0) })
            let probabilities = (0..<count).reversed().map { "\"L\($0)\":\($0 == 0 ? 1_000_000 : 0)" }.joined(separator: ",")
            let json = "{\"answers\":{\"q\":{\"kind\":\"score\",\"score\":\(count - 1),\"probabilities\":{\(probabilities)},\"confidence\":9}},\"usage\":{\"input_tokens\":0,\"cost_microunits\":0}}"
            let result = try selected(ScoreRouter(thresholdMillionths: 9).routeRecorded(.success(Data(json.utf8)), question: "q", levels: levels))
            XCTAssertEqual(result.level.value, count - 1)
            XCTAssertEqual(result.probabilities.map(\.millionths), [1_000_000] + Array(repeating: 0, count: count - 1))
        }
    }

    func testMaximumHostQuestionShapeAndExactByteAndStringLimits() throws {
        let levels = try OrderedScore((0..<255).map { ScoreLevel(label: "L\($0)", value: $0) })
        let probabilities = (0..<255).map { "\"L\($0)\":\($0 == 0 ? 1_000_000 : 0)" }.joined(separator: ",")
        let answer = "{\"kind\":\"score\",\"score\":254,\"probabilities\":{\(probabilities)},\"confidence\":0}"
        let answers = (0..<32).map { "\"q\($0)\":\(answer)" }.joined(separator: ",")
        let json = "{\"answers\":{\(answers)},\"usage\":{\"input_tokens\":18446744073709551615,\"cost_microunits\":0}}"
        let router = try ScoreRouter(thresholdMillionths: 0)
        XCTAssertEqual(try selected(router.routeRecorded(.success(Data(json.utf8)), question: "q31", levels: levels)).ordinal, 254)
        let padded = Data((valid + String(repeating: " ", count: 1_048_576 - valid.utf8.count)).utf8)
        XCTAssertEqual(try selected(router.routeRecorded(.success(padded), question: "attention", levels: self.levels())).ordinal, 1)
        let longLabel = String(repeating: "x", count: 1024)
        let longLevels = try OrderedScore([ScoreLevel(label: longLabel, value: 0), ScoreLevel(label: "high", value: 1)])
        let escaped = valid.replacingOccurrences(of: "\"low\"", with: "\"" + String(repeating: "\\u0078", count: 1024) + "\"")
        XCTAssertEqual(try selected(router.routeRecorded(.success(Data(escaped.utf8)), question: "attention", levels: longLevels)).ordinal, 1)
    }

    func testUnicodeLabelsAndQuestionUseExactUTF8NotCanonicalEquality() throws {
        let levels = try OrderedScore([ScoreLevel(label: "é", value: 9), ScoreLevel(label: "e\u{301}", value: -9)])
        let json = #"{"answers":{"é":{"kind":"score","score":1,"probabilities":{"e\u0301":0,"\u00e9":1000000},"confidence":800000},"e\u0301":{"kind":"noul","noul":0}},"usage":{"input_tokens":0,"cost_microunits":0}}"#
        let router = try ScoreRouter(thresholdMillionths: 800_000)
        let result = try selected(router.routeRecorded(.success(Data(json.utf8)), question: "é", levels: levels))
        XCTAssertEqual(result.level.value, -9)
        XCTAssertEqual(result.probabilities.map(\.millionths), [1_000_000, 0])
        XCTAssertEqual(router.routeRecorded(.success(Data(json.utf8)), question: "e\u{301}", levels: levels), .fallback(.malformedResult))
    }

    func testMalformedSelectedAnswerNeverExposesPartialOrLowConfidenceResult() throws {
        let bad = [
            valid.replacingOccurrences(of: "\"score\":1", with: "\"score\":2"),
            valid.replacingOccurrences(of: "\"score\":1", with: "\"score\":-1"),
            valid.replacingOccurrences(of: "\"score\":1,", with: ""),
            valid.replacingOccurrences(of: "\"kind\":\"score\"", with: "\"kind\":\"choice\""),
            valid.replacingOccurrences(of: "\"confidence\":800000", with: "\"confidence\":0,\"extra\":0"),
            valid.replacingOccurrences(of: "\"confidence\":800000", with: "\"confidence\":1000001"),
            valid.replacingOccurrences(of: "\"high\":0", with: "\"high\":1"),
            valid.replacingOccurrences(of: "\"high\":0", with: "\"unknown\":0"),
            valid.replacingOccurrences(of: ",\"high\":0", with: ""),
            valid.replacingOccurrences(of: "\"low\":1000000", with: "\"low\":1000001"),
            valid.replacingOccurrences(of: "\"probabilities\":{\"low\":1000000,\"high\":0}", with: "\"probabilities\":[]")
        ]
        for json in bad { XCTAssertEqual(try route(json, threshold: 0), .fallback(.malformedResult), json) }
    }

    func testRejectsDuplicateFieldsIncludingEscapedKeysAtEveryObject() throws {
        for (target, replacement) in [
            ("\"answers\":", "\"answers\":{},\"answers\":"),
            ("\"attention\":", "\"attention\":{},\"attention\":"),
            ("\"score\":1", "\"score\":1,\"sc\\u006fre\":0"),
            ("\"high\":0", "\"high\":0,\"h\\u0069gh\":0"),
            ("\"input_tokens\":12", "\"input_tokens\":12,\"input_tokens\":0"),
            ("\"noul\":500000", "\"noul\":500000,\"noul\":500000")
        ] {
            XCTAssertEqual(try route(valid.replacingOccurrences(of: target, with: replacement)), .fallback(.malformedResult))
        }
    }

    func testRejectsBoolFloatNonfiniteOverflowAndInvalidJSON() throws {
        for field in ["\"score\":1", "\"confidence\":800000", "\"high\":0", "\"input_tokens\":12"] {
            let key = String(field.prefix(through: field.firstIndex(of: ":")!))
            for number in ["true", "false", "null", "1.0", "1e0", "-0", "NaN", "Infinity", "01", "18446744073709551616"] {
                XCTAssertEqual(try route(valid.replacingOccurrences(of: field, with: key + number)), .fallback(.malformedResult))
            }
        }
        for json in ["", "{}", valid + "{}", valid + "x", String(valid.dropLast()),
                     valid.replacingOccurrences(of: "\"low\"", with: "\"\\uD800\""),
                     valid.replacingOccurrences(of: "\"low\"", with: "\"lo\nw\""),
                     valid.replacingOccurrences(of: "\"low\"", with: "\"\\q\""),
                     valid.replacingOccurrences(of: "\"usage\":", with: "\"unexpected\":"),
                     valid.replacingOccurrences(of: "\"input_tokens\":12", with: "\"input_tokens\":[]")] {
            XCTAssertEqual(try route(json), .fallback(.malformedResult))
        }
        XCTAssertEqual(try selected(route(" \n" + valid + "\t\r")).ordinal, 1)
    }

    func testBoundsAndInvalidUTF8AndBackendFailure() throws {
        let router = try ScoreRouter(thresholdMillionths: 0)
        let levels = try levels()
        func refuse(_ data: Data, question: String = "attention") {
            XCTAssertEqual(router.routeRecorded(.success(data), question: question, levels: levels), .fallback(.malformedResult))
        }
        refuse(Data(repeating: 32, count: 1_048_577))
        refuse(Data([0xff]))
        refuse(Data(valid.utf8), question: "")
        refuse(Data(valid.utf8), question: String(repeating: "x", count: 1025))
        refuse(Data(valid.replacingOccurrences(of: "\"low\"", with: "\"" + String(repeating: "x", count: 1025) + "\"").utf8))
        refuse(Data((String(repeating: "{\"x\":", count: 1000) + "0" + String(repeating: "}", count: 1000)).utf8))
        let tooMany = (0..<256).map { "\"\($0)\":0" }.joined(separator: ",")
        refuse(Data("{\(tooMany)}".utf8))
        let objects = (0..<68).map { "\"\($0)\":{}" }.joined(separator: ",")
        refuse(Data("{\(objects)}".utf8))
        XCTAssertEqual(router.routeRecorded(.failure(Failure.test), question: "attention", levels: levels), .fallback(.backendError))
    }
}

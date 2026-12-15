import XCTest
@testable import CogletSurface

final class NoulScreenTests: XCTestCase {
    private enum BackendFailure: Error { case unavailable }

    private func probability(_ value: Int) throws -> DecisionProbability {
        try DecisionProbability(millionths: value)
    }

    func testInclusiveThresholdBoundaryMatrix() throws {
        let values = [0, 1, 499_999, 500_000, 500_001, 799_999, 800_000, 800_001, 999_999, 1_000_000]
        for threshold in values {
            let screen = try NoulScreen(thresholdMillionths: threshold)
            XCTAssertEqual(screen, NoulScreen(threshold: try probability(threshold)))
            for value in values {
                let p = try probability(value)
                XCTAssertEqual(
                    screen.screen(.success(.noul(trueMillionths: value))),
                    value >= threshold ? .proceed(p) : .skip(p),
                    "P(true)=\(value), threshold=\(threshold)"
                )
            }
        }
    }

    func testJustBelowEqualityAndJustAbove() throws {
        for threshold in [1, 500_000, 800_000, 999_999] {
            let screen = try NoulScreen(thresholdMillionths: threshold)
            XCTAssertEqual(screen.screen(.success(.noul(trueMillionths: threshold - 1))),
                           .skip(try probability(threshold - 1)))
            XCTAssertEqual(screen.screen(.success(.noul(trueMillionths: threshold))),
                           .proceed(try probability(threshold)))
            XCTAssertEqual(screen.screen(.success(.noul(trueMillionths: threshold + 1))),
                           .proceed(try probability(threshold + 1)))
        }
    }

    func testInvalidThresholdThrowsWithoutClamping() {
        for value in [Int.min, -1, 1_000_001, Int.max] {
            XCTAssertThrowsError(try NoulScreen(thresholdMillionths: value)) { error in
                XCTAssertEqual(error as? DecisionError, .invalidProbability)
            }
        }
    }

    func testMalformedAnswerFallsBackEvenAtPermissiveThreshold() throws {
        for threshold in [0, 500_000, 1_000_000] {
            let screen = try NoulScreen(thresholdMillionths: threshold)
            for value in [Int.min, -1, 1_000_001, Int.max] {
                XCTAssertEqual(screen.screen(.success(.noul(trueMillionths: value))),
                               .fallback(.malformedResult))
            }
            for confidence in [Int.min, 0, 1_000_000, Int.max] {
                XCTAssertEqual(screen.screen(.success(.choice(label: "true", confidenceMillionths: confidence))),
                               .fallback(.malformedResult))
            }
        }
    }

    func testBackendFailureReturnsExplicitFallback() throws {
        for threshold in [0, 500_000, 1_000_000] {
            XCTAssertEqual(try NoulScreen(thresholdMillionths: threshold)
                .screen(.failure(BackendFailure.unavailable)), .fallback(.backendError))
        }
    }

    func testRawProbabilityIsNotCertaintyOrApproval() throws {
        let screen = try NoulScreen(thresholdMillionths: 800_000)
        let router = try DecisionRouter(thresholdMillionths: 800_000)
        for value in [0, 1, 10_000, 200_000] {
            let answer: Result<DecisionAnswer, any Error> = .success(.noul(trueMillionths: value))
            XCTAssertEqual(screen.screen(answer), .skip(try probability(value)))
            XCTAssertEqual(router.routeNoul(answer), .confident(verdict: false))
            XCTAssertFalse(router.routeNoul(answer).isApproval)
        }
        let tie: Result<DecisionAnswer, any Error> = .success(.noul(trueMillionths: 500_000))
        XCTAssertEqual(screen.screen(tie), .skip(try probability(500_000)))
        // Proceed is a raw comparison at an explicitly permissive threshold,
        // never a confident true verdict or a grant to perform an effect.
        XCTAssertEqual(try NoulScreen(thresholdMillionths: 500_000).screen(tie),
                       .proceed(try probability(500_000)))
        XCTAssertEqual(try NoulScreen(thresholdMillionths: 500_001).screen(tie),
                       .skip(try probability(500_000)))
        XCTAssertEqual(try DecisionRouter(thresholdMillionths: 0).routeNoul(tie),
                       .escalate(.lowConfidence))
    }

    func testScreeningDoesNotExecuteCallerCallbacksAndReplayIsStable() throws {
        var calls = 0
        let expensiveCall = { calls += 1 }
        let fallback = { calls += 1 }
        let screen = try NoulScreen(thresholdMillionths: 800_000)
        let answers: [Result<DecisionAnswer, any Error>] = [
            .success(.noul(trueMillionths: 1_000_000)),
            .success(.noul(trueMillionths: 0)),
            .success(.noul(trueMillionths: 500_000)),
            .success(.noul(trueMillionths: -1)),
            .success(.choice(label: "true", confidenceMillionths: 1_000_000)),
            .failure(BackendFailure.unavailable)
        ]
        let recorded = answers.map { screen.screen($0) }
        for _ in 0..<100 {
            XCTAssertEqual(answers.map { screen.screen($0) }, recorded)
        }
        // Holding callbacks does not hand them to the helper or execute them.
        withExtendedLifetime((expensiveCall, fallback)) {
            XCTAssertEqual(calls, 0)
        }
        // Effects happen only if the caller explicitly invokes its own callback.
        expensiveCall()
        fallback()
        XCTAssertEqual(calls, 2)
    }
}

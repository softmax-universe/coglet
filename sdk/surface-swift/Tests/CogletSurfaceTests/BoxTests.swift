import XCTest
import CogletSurface

final class BoxTests: XCTestCase {
    private struct Boom: Swift.Error {}
    private let full = BoxEdges(left: 0, top: 0, right: 10, bottom: 20)

    private func context(width: Int = 10, height: Int = 20,
                         request: String? = nil, question: String? = nil) throws -> BoxContext {
        try BoxContext(width: width, height: height, coordinates: .topLeftHalfOpenIntegerPixels,
                       requestID: request, questionID: question)
    }

    private func route(_ edges: BoxEdges?, confidence: Int? = 800_000,
                       threshold: Int = 800_000) throws -> BoxRoute {
        try BoxRouter(thresholdMillionths: threshold).route(
            .success(BoxAnswer(edges: edges, confidenceMillionths: confidence)), context: context())
    }

    func testPublicUsageAndHalfOpenEdges() throws {
        let image = try context(request: "frame-42", question: "target")
        let recorded = BoxAnswer(edges: full, confidenceMillionths: 800_000,
                                 requestID: "frame-42", questionID: "target")
        let router = try BoxRouter(thresholdMillionths: 800_000)
        guard case .selected(let box) = router.route(.success(recorded), context: image) else {
            return XCTFail("equality must select full image")
        }
        XCTAssertEqual(box.edges, full)
        XCTAssertEqual(box.context, image)
        XCTAssertEqual(box.width, 10)
        XCTAssertEqual(box.height, 20)
        XCTAssertEqual(box.areaPixels, 200)
        XCTAssertEqual(box.confidence.millionths, 800_000)
        XCTAssertEqual(image.coordinates, .topLeftHalfOpenIntegerPixels)
        guard case .selected(let pixel) = try route(.init(left: 9, top: 19, right: 10, bottom: 20)) else {
            return XCTFail("last pixel is inside image")
        }
        XCTAssertEqual(pixel.areaPixels, 1)
    }

    func testDimensionBoundsAndMaximumAreaWithoutOverflow() throws {
        for bad in [Int.min, -1, 0, BoxContext.maximumDimension + 1, Int.max] {
            XCTAssertThrowsError(try context(width: bad)) { XCTAssertEqual($0 as? BoxError, .invalidDimensions) }
            XCTAssertThrowsError(try context(height: bad)) { XCTAssertEqual($0 as? BoxError, .invalidDimensions) }
        }
        for size in [1, BoxContext.maximumDimension] {
            let image = try context(width: size, height: size)
            let answer = BoxAnswer(edges: .init(left: 0, top: 0, right: size, bottom: size),
                                   confidenceMillionths: 0)
            guard case .selected(let box) = try BoxRouter(thresholdMillionths: 0)
                .route(.success(answer), context: image) else { return XCTFail("bounded size must select") }
            XCTAssertEqual(box.areaPixels, UInt64(size) * UInt64(size))
        }
    }

    func testInvalidEdgeTableIncludingExtremesAndLowConfidence() throws {
        let invalid: [BoxEdges] = [
            .init(left: -1, top: 0, right: 10, bottom: 20),
            .init(left: 0, top: -1, right: 10, bottom: 20),
            .init(left: 0, top: 0, right: 11, bottom: 20),
            .init(left: 0, top: 0, right: 10, bottom: 21),
            .init(left: 5, top: 0, right: 5, bottom: 20),
            .init(left: 0, top: 5, right: 10, bottom: 5),
            .init(left: 9, top: 0, right: 8, bottom: 20),
            .init(left: 0, top: 19, right: 10, bottom: 18),
            .init(left: Int.min, top: Int.min, right: Int.max, bottom: Int.max),
            .init(left: Int.max, top: 0, right: Int.min, bottom: 20),
            .init(left: 0, top: Int.max, right: 10, bottom: Int.min),
        ]
        for edges in invalid {
            for confidence in [0, 1_000_000] {
                XCTAssertEqual(try route(edges, confidence: confidence), .refuse(.malformedResult), "\(edges)")
            }
        }
        // Independently put every Int extreme into every edge field.
        for bad in [Int.min, Int.max] {
            for edges in [BoxEdges(left: bad, top: 0, right: 10, bottom: 20),
                          BoxEdges(left: 0, top: bad, right: 10, bottom: 20),
                          BoxEdges(left: 0, top: 0, right: bad, bottom: 20),
                          BoxEdges(left: 0, top: 0, right: 10, bottom: bad)] {
                XCTAssertEqual(try route(edges), .refuse(.malformedResult))
            }
        }
    }

    func testProbabilityAndThresholdBounds() throws {
        // Integer-only API cannot represent NaN, infinity, fractional or ambiguous units.
        for bad in [Int.min, -1, 1_000_001, Int.max] {
            XCTAssertEqual(try route(full, confidence: bad), .refuse(.malformedResult))
            XCTAssertThrowsError(try BoxRouter(thresholdMillionths: bad)) {
                XCTAssertEqual($0 as? DecisionError, .invalidProbability)
            }
        }
        for threshold in [0, 1, 500_000, 999_999, 1_000_000] {
            for confidence in [0, max(0, threshold - 1), threshold, min(1_000_000, threshold + 1), 1_000_000] {
                let result = try route(full, confidence: confidence, threshold: threshold)
                if confidence >= threshold {
                    guard case .selected = result else { return XCTFail("equality/above must select") }
                } else {
                    XCTAssertEqual(result, .escalate(.lowConfidence))
                }
            }
        }
        XCTAssertEqual(BoxRouter(threshold: try DecisionProbability(millionths: 42)).threshold.millionths, 42)
    }

    func testMissingMalformedAndBackendRefusals() throws {
        let router = try BoxRouter(thresholdMillionths: 0)
        let image = try context()
        XCTAssertEqual(router.route(.failure(Boom()), context: image), .refuse(.backendError))
        XCTAssertEqual(router.route(.success(nil), context: image), .refuse(.missingAnswer))
        XCTAssertEqual(try route(nil), .refuse(.malformedResult))
        XCTAssertEqual(try route(full, confidence: nil), .refuse(.malformedResult))
        XCTAssertEqual(try route(nil, confidence: nil), .refuse(.malformedResult))
    }

    func testOptionalBindingsRequireExactBytesWhenExpected() throws {
        let router = try BoxRouter(thresholdMillionths: 800_000)
        let image = try context(request: "request", question: "\u{e9}")
        for (request, question) in [(nil, "\u{e9}"), ("wrong", "\u{e9}"),
                                    ("request", nil), ("request", "e\u{301}"),
                                    ("request", "wrong")] as [(String?, String?)] {
            let answer = BoxAnswer(edges: full, confidenceMillionths: 0, requestID: request, questionID: question)
            XCTAssertEqual(router.route(.success(answer), context: image), .refuse(.bindingMismatch))
        }
        let matched = BoxAnswer(edges: full, confidenceMillionths: 800_000,
                                requestID: "request", questionID: "\u{e9}")
        guard case .selected = router.route(.success(matched), context: image) else { return XCTFail("match") }
        // Either expectation can be supplied independently; extra well-formed IDs are just metadata.
        for image in [try context(request: "request"), try context(question: "\u{e9}"), try context()] {
            guard case .selected = router.route(.success(matched), context: image) else { return XCTFail("partial match") }
        }
    }

    func testBindingShapeBounds() throws {
        for bad in ["", String(repeating: "a", count: 1025), String(repeating: "é", count: 513)] {
            XCTAssertThrowsError(try context(request: bad)) { XCTAssertEqual($0 as? BoxError, .invalidBinding) }
            XCTAssertThrowsError(try context(question: bad)) { XCTAssertEqual($0 as? BoxError, .invalidBinding) }
            for (request, question) in [(bad, nil), (nil, bad)] as [(String?, String?)] {
                let recorded = BoxAnswer(edges: full, confidenceMillionths: 0,
                                         requestID: request, questionID: question)
                XCTAssertEqual(try BoxRouter(thresholdMillionths: 0).route(.success(recorded), context: context()),
                               .refuse(.malformedResult))
            }
        }
        for label in [String(repeating: "a", count: 1024), String(repeating: "é", count: 512)] {
            let image = try context(request: label, question: label)
            let answer = BoxAnswer(edges: full, confidenceMillionths: 800_000, requestID: label, questionID: label)
            guard case .selected = try BoxRouter(thresholdMillionths: 800_000)
                .route(.success(answer), context: image) else { return XCTFail("maximum binding") }
        }
    }

    func testExhaustiveSmallGeometryAndDeterministicUnchangedInputs() throws {
        let router = try BoxRouter(thresholdMillionths: 800_000)
        let image = try context(width: 3, height: 2)
        let originalImage = image
        var selections = 0
        for left in -1...4 { for right in -1...4 { for top in -1...3 { for bottom in -1...3 {
            let edges = BoxEdges(left: left, top: top, right: right, bottom: bottom)
            let answer = BoxAnswer(edges: edges, confidenceMillionths: 800_000)
            let original = answer
            let first = router.route(.success(answer), context: image)
            for _ in 0..<3 { XCTAssertEqual(first, router.route(.success(answer), context: image)) }
            XCTAssertEqual(answer, original)
            XCTAssertEqual(image, originalImage)
            if left >= 0 && left < right && right <= 3 && top >= 0 && top < bottom && bottom <= 2 {
                guard case .selected(let box) = first else { return XCTFail("valid geometry refused") }
                XCTAssertEqual(box.edges, edges)
                XCTAssertEqual(box.width, right - left)
                XCTAssertEqual(box.height, bottom - top)
                selections += 1
            } else {
                XCTAssertEqual(first, .refuse(.malformedResult))
            }
        } } } }
        XCTAssertEqual(selections, 18) // C(4,2) horizontal intervals * C(3,2) vertical intervals.
    }
}

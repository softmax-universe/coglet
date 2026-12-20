import Foundation
import XCTest
@testable import CogletSurface

final class PrefixCompactionTests: XCTestCase {
    private func controller(_ prefix: String = "old α\nKEEP\n", cut: Int = 7) throws -> PrefixController {
        try PrefixController(prefix: prefix, cutBytes: cut, nowMilliseconds: 10,
                             trustedExpiresMilliseconds: 100, hardCeilingBasisPoints: 9000)
    }

    private func summary(_ c: PrefixController, _ text: String = "digest\n") throws -> PrefixSummary {
        try PrefixSummary(binding: c.binding, text: text)
    }

    private func occupancy(_ used: UInt64) -> PrefixOccupancy { .init(used: used, capacity: 100) }

    private func snapshot(_ c: PrefixController) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return try encoder.encode(c)
    }

    private func restored(_ c: PrefixController) throws -> PrefixController {
        try JSONDecoder().decode(PrefixController.self, from: snapshot(c))
    }

    func testWarmBytesExactExpiryAndOnceOnlyActivation() throws {
        var c = try controller()
        let original = Array(c.prefix.utf8)
        let job = try summary(c)
        try c.stage(nowMilliseconds: 11, summary: job)
        for now: UInt64 in [11, 50, 99] {
            XCTAssertEqual(try c.observe(nowMilliseconds: now, occupancy: occupancy(89)), .preserved)
            XCTAssertEqual(Array(c.prefix.utf8), original)
        }
        XCTAssertEqual(try c.observe(nowMilliseconds: 100, occupancy: occupancy(89)), .activated)
        XCTAssertEqual(Array(c.prefix.utf8), Array("digest\nKEEP\n".utf8))
        XCTAssertEqual(c.cutBytes, 7)
        XCTAssertEqual(c.generation, 1)
        XCTAssertNil(c.staged)
        for now: UInt64 in [100, 101] {
            XCTAssertEqual(try c.observe(nowMilliseconds: now, occupancy: occupancy(100)), .needsSummary)
            XCTAssertEqual(c.prefix, "digest\nKEEP\n")
        }
        let before = try snapshot(c)
        XCTAssertThrowsError(try c.stage(nowMilliseconds: 200, summary: job)) {
            XCTAssertEqual($0 as? PrefixCompactionError, .wrongBinding)
        }
        XCTAssertEqual(try snapshot(c), before)
    }

    func testInclusiveCeilingAndMissingSummary() throws {
        var c = try controller()
        try c.stage(nowMilliseconds: 10, summary: summary(c))
        XCTAssertEqual(try c.observe(nowMilliseconds: 10, occupancy: occupancy(89)), .preserved)
        XCTAssertEqual(try c.observe(nowMilliseconds: 10, occupancy: occupancy(90)), .activated)
        for (now, used): (UInt64, UInt64) in [(100, 1), (10, 90)] {
            var missing = try controller()
            let original = Array(missing.prefix.utf8)
            XCTAssertEqual(try missing.observe(nowMilliseconds: now, occupancy: occupancy(used)), .needsSummary)
            XCTAssertEqual(Array(missing.prefix.utf8), original)
            try missing.stage(nowMilliseconds: now, summary: summary(missing))
            XCTAssertEqual(Array(missing.prefix.utf8), original) // stage never activates
            XCTAssertEqual(try missing.observe(nowMilliseconds: now, occupancy: occupancy(used)), .activated)
        }
    }

    func testWrongPrefixCutGenerationAndCanonicalEquivalentBytesRefused() throws {
        var c = try controller()
        for other in [try controller("old β\nKEEP\n"), try controller(c.prefix, cut: 3)] {
            let before = try snapshot(c)
            XCTAssertThrowsError(try c.stage(nowMilliseconds: 50, summary: summary(other))) {
                XCTAssertEqual($0 as? PrefixCompactionError, .wrongBinding)
            }
            XCTAssertEqual(try snapshot(c), before)
        }
        let job = try summary(c, c.binding.input) // identical replacement still consumes generation
        try c.stage(nowMilliseconds: 10, summary: job)
        XCTAssertEqual(try c.observe(nowMilliseconds: 100, occupancy: occupancy(1)), .activated)
        let before = try snapshot(c)
        XCTAssertThrowsError(try c.stage(nowMilliseconds: 100, summary: job))
        XCTAssertEqual(try snapshot(c), before)

        var composed = try controller("éTAIL", cut: 2)
        let decomposed = try controller("e\u{301}TAIL", cut: 3)
        XCTAssertEqual(composed.prefix, decomposed.prefix) // Swift String equality is unsuitable
        XCTAssertNotEqual(composed.binding, decomposed.binding)
        let bytes = try snapshot(composed)
        XCTAssertThrowsError(try composed.stage(nowMilliseconds: 10, summary: summary(decomposed)))
        XCTAssertEqual(try snapshot(composed), bytes)
        // Same byte cut and total length, still canonically equivalent, still wrong binding.
        var a = try controller("ée\u{301}TAIL", cut: 5)
        let b = try controller("e\u{301}éTAIL", cut: 5)
        XCTAssertEqual(a.prefix, b.prefix)
        XCTAssertNotEqual(a.binding, b.binding)
        XCTAssertThrowsError(try a.stage(nowMilliseconds: 10, summary: summary(b)))
    }

    func testRegressingClockInvalidOccupancyAndDuplicateStageAreAtomic() throws {
        var c = try controller()
        try c.stage(nowMilliseconds: 20, summary: summary(c))
        let before = try snapshot(c)
        XCTAssertThrowsError(try c.observe(nowMilliseconds: 19, occupancy: occupancy(90)))
        XCTAssertThrowsError(try c.stage(nowMilliseconds: 19, summary: summary(c)))
        XCTAssertThrowsError(try c.setExpiry(nowMilliseconds: 19, trustedExpiresMilliseconds: 500))
        XCTAssertEqual(try snapshot(c), before)
        for invalid in [PrefixOccupancy(used: 0, capacity: 0), .init(used: 101, capacity: 100)] {
            XCTAssertThrowsError(try c.observe(nowMilliseconds: 100, occupancy: invalid))
            XCTAssertEqual(try snapshot(c), before)
        }
        XCTAssertThrowsError(try c.stage(nowMilliseconds: 50, summary: summary(c)))
        XCTAssertEqual(try snapshot(c), before)
        XCTAssertEqual(try c.observe(nowMilliseconds: 20, occupancy: occupancy(90)), .activated)
    }

    func testUTF8ScalarCutsNotCharacterCutsAndLimits() throws {
        for cut in [-1, 0, 5, 99] { // 5 splits α
            XCTAssertThrowsError(try controller("old α\n", cut: cut))
        }
        // A cut inside a grapheme cluster is valid if it is a scalar boundary.
        var c = try controller("e\u{301}TAIL", cut: 1)
        XCTAssertEqual(Array(c.binding.input.utf8), [101])
        try c.stage(nowMilliseconds: 10, summary: summary(c, "x"))
        XCTAssertEqual(try c.observe(nowMilliseconds: 100, occupancy: occupancy(0)), .activated)
        XCTAssertEqual(Array(c.prefix.utf8), Array("x\u{301}TAIL".utf8))
        for bps: UInt16 in [0, 10001] {
            XCTAssertThrowsError(try PrefixController(prefix: "x", cutBytes: 1, nowMilliseconds: 0,
                trustedExpiresMilliseconds: 1, hardCeilingBasisPoints: bps))
        }
        XCTAssertThrowsError(try controller(String(repeating: "x", count: PrefixController.maxPrefixBytes + 1)))
        for text in [" \n", String(repeating: "x", count: PrefixController.maxSummaryScalars + 1),
                     String(repeating: "😀", count: PrefixController.maxSummaryBytes / 4 + 1)] {
            XCTAssertThrowsError(try summary(c, text))
        }
        // Scalars, not extended grapheme clusters, are counted.
        XCTAssertThrowsError(try summary(c, "e" + String(repeating: "\u{301}", count: 6000)))
        XCTAssertNoThrow(try summary(c, String(repeating: "x", count: 6000)))
        XCTAssertNoThrow(try summary(c, String(repeating: "😀", count: 4096)))
    }

    func testFullWidthCeilingAndCompactedSizeBound() throws {
        var c = try PrefixController(prefix: String(repeating: "x", count: PrefixController.maxPrefixBytes),
            cutBytes: 1, nowMilliseconds: 0, trustedExpiresMilliseconds: .max, hardCeilingBasisPoints: 10000)
        let before = try snapshot(c)
        XCTAssertThrowsError(try c.stage(nowMilliseconds: 0, summary: summary(c, "xx")))
        XCTAssertEqual(try snapshot(c), before)
        try c.stage(nowMilliseconds: 0, summary: summary(c, "y"))
        XCTAssertEqual(try c.observe(nowMilliseconds: 0, occupancy: .init(used: .max - 1, capacity: .max)), .preserved)
        XCTAssertEqual(try c.observe(nowMilliseconds: 0, occupancy: .init(used: .max, capacity: .max)), .activated)
        XCTAssertEqual(c.prefix.utf8.count, PrefixController.maxPrefixBytes)
        var fractional = try PrefixController(prefix: "x", cutBytes: 1, nowMilliseconds: 0,
            trustedExpiresMilliseconds: .max, hardCeilingBasisPoints: 3333)
        try fractional.stage(nowMilliseconds: 0, summary: summary(fractional, "y"))
        XCTAssertEqual(try fractional.observe(nowMilliseconds: 0, occupancy: .init(used: 3332, capacity: 10000)), .preserved)
        XCTAssertEqual(try fractional.observe(nowMilliseconds: 0, occupancy: .init(used: 3333, capacity: 10000)), .activated)
    }

    func testExpiryUpdateAndRestartBeforeAfterActivation() throws {
        var uninterrupted = try controller()
        try uninterrupted.stage(nowMilliseconds: 11, summary: summary(uninterrupted))
        try uninterrupted.setExpiry(nowMilliseconds: 90, trustedExpiresMilliseconds: 200)
        var replayed = try restored(uninterrupted)
        for (now, used): (UInt64, UInt64) in [(100, 89), (199, 89), (200, 89), (201, 90), (300, 1)] {
            replayed = try restored(replayed)
            XCTAssertEqual(try uninterrupted.observe(nowMilliseconds: now, occupancy: occupancy(used)),
                           try replayed.observe(nowMilliseconds: now, occupancy: occupancy(used)))
            XCTAssertEqual(try snapshot(uninterrupted), try snapshot(replayed))
        }
        XCTAssertEqual(replayed.generation, 1)
        XCTAssertEqual(replayed.prefix, "digest\nKEEP\n")
        // A new generation can be explicitly staged; the old job cannot be replayed.
        try replayed.stage(nowMilliseconds: 300, summary: summary(replayed, "next\n"))
        XCTAssertEqual(try replayed.observe(nowMilliseconds: 300, occupancy: occupancy(1)), .activated)
        XCTAssertEqual(replayed.generation, 2)
        XCTAssertEqual(replayed.prefix, "next\nKEEP\n")
    }

    func testCorruptSnapshotsFailClosed() throws {
        var c = try controller()
        try c.stage(nowMilliseconds: 11, summary: summary(c))
        let valid = try XCTUnwrap(JSONSerialization.jsonObject(with: snapshot(c)) as? [String: Any])
        func reject(_ object: [String: Any], file: StaticString = #filePath, line: UInt = #line) throws {
            let data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
            XCTAssertThrowsError(try JSONDecoder().decode(PrefixController.self, from: data), file: file, line: line)
        }
        for (key, value): (String, Any) in [
            ("cutBytes", 999), ("cutBytes", -1), ("cutBytes", 5), ("hardCeilingBasisPoints", 0),
            ("hardCeilingBasisPoints", 10001), ("generation", -1),
            ("generation", NSNumber(value: UInt64.max)), ("lastMilliseconds", -1),
            ("expiresMilliseconds", "100"), ("extra", true),
            ("prefix", String(repeating: "x", count: PrefixController.maxPrefixBytes + 1))
        ] {
            var invalid = valid
            invalid[key] = value
            try reject(invalid)
        }
        for key in valid.keys {
            var invalid = valid
            invalid.removeValue(forKey: key)
            try reject(invalid)
        }
        for key in ["prefix", "cutBytes", "generation"] {
            var invalid = valid
            var job = try XCTUnwrap(invalid["staged"] as? [String: Any])
            var binding = try XCTUnwrap(job["binding"] as? [String: Any])
            binding[key] = key == "prefix" ? "other" : 3
            job["binding"] = binding
            invalid["staged"] = job
            try reject(invalid)
        }
        for (key, value): (String, Any) in [("text", ""), ("extra", true)] {
            var invalid = valid
            var job = try XCTUnwrap(invalid["staged"] as? [String: Any])
            job[key] = value
            invalid["staged"] = job
            try reject(invalid)
        }
        var invalid = valid
        var job = try XCTUnwrap(invalid["staged"] as? [String: Any])
        var binding = try XCTUnwrap(job["binding"] as? [String: Any])
        binding["extra"] = true
        job["binding"] = binding
        invalid["staged"] = job
        try reject(invalid)
        XCTAssertEqual(try restored(c), c)
        XCTAssertEqual(try snapshot(c), try snapshot(restored(c)))
    }
}

import Foundation
import XCTest
@testable import SoftmaxRuntime

#if COGLET_RUNTIME_TEST_HOOKS
final class RuntimePeerClockTests: XCTestCase {
    func testConservativeBoundNeverExtendsDeadline() throws {
        let origin = RuntimeWorkClockMapping(runtimeUS: 1000, continuousUS: 100)
        let sample = RuntimePeerClockSample(peer: "hub:peer", instance: "instance", logicalUS: 9000, beforeUS: 200, afterUS: 220)
        XCTAssertEqual(try sample.conservativeOffset(origin: origin, now: 230), 7880)
        // Receiver sample instant may be anywhere in the supervisor bracket.
        for instant: UInt64 in 200...220 {
            let actualOffset = Int64(9000 - (1000 + instant - 100))
            XCTAssertLessThanOrEqual(try sample.conservativeOffset(origin: origin, now: 230), actualOffset)
        }
    }

    func testHalfSecondBracketShortensRatherThanExtendsDeadline() throws {
        let origin = RuntimeWorkClockMapping(runtimeUS: 1000, continuousUS: 100)
        let sample = RuntimePeerClockSample(peer: "p", instance: "i", logicalUS: 900000, beforeUS: 200, afterUS: 500200)
        let offset = try sample.conservativeOffset(origin: origin, now: 500201)
        XCTAssertEqual(offset, 398900)
        for instant: UInt64 in [200, 150200, 500200] {
            XCTAssertLessThanOrEqual(offset, Int64(900000 - (1000 + instant - 100)))
        }
        let over = RuntimePeerClockSample(peer: "p", instance: "i", logicalUS: 900000, beforeUS: 200, afterUS: 500201)
        XCTAssertThrowsError(try over.conservativeOffset(origin: origin, now: 500202))
    }

    func testRejectsStaleUncertainAndInvalidSamples() {
        let origin = RuntimeWorkClockMapping(runtimeUS: 1000, continuousUS: 100)
        let samples = [
            RuntimePeerClockSample(peer: "p", instance: "i", logicalUS: 9000, beforeUS: 99, afterUS: 220),
            RuntimePeerClockSample(peer: "p", instance: "i", logicalUS: 9000, beforeUS: 220, afterUS: 200),
            RuntimePeerClockSample(peer: "p", instance: "i", logicalUS: 9000, beforeUS: 200, afterUS: 500201),
            RuntimePeerClockSample(peer: "p", instance: "", logicalUS: 9000, beforeUS: 200, afterUS: 220),
            RuntimePeerClockSample(peer: "p", instance: "i", logicalUS: UInt64.max, beforeUS: 200, afterUS: 220)
        ]
        for sample in samples {
            XCTAssertThrowsError(try sample.conservativeOffset(origin: origin, now: 100300))
        }
        let sample = RuntimePeerClockSample(peer: "p", instance: "i", logicalUS: 9000, beforeUS: 200, afterUS: 220)
        XCTAssertThrowsError(try sample.conservativeOffset(origin: origin, now: 219))
        XCTAssertThrowsError(try sample.conservativeOffset(origin: origin, now: 2000101))
    }

    func testConsumerReplacesOnlyMatchingProofPeerAndDoesNotPersist() throws {
        let now = try runtimeContinuousMicros()
        let origin = RuntimeWorkClockMapping(runtimeUS: 1000, continuousUS: now - 100)
        let config = WorkRouterConfig(hubStateDir: URL(fileURLWithPath: "/unused"),
            routerBindingURL: URL(fileURLWithPath: "/unused/binding"), hubExecutable: URL(fileURLWithPath: "/unused/helper"),
            peering: ["drive": ["peers": ["hub:peer": ["receiver_clock_offset": -123, "addresses": ["127.0.0.1:1"]]]]],
            lifetimeS: 60, grantTTLUS: 1000000, runtimeEpochAtStartUS: 1)
        let sample = RuntimePeerClockSample(peer: "hub:peer", instance: "live", logicalUS: 9000, beforeUS: now - 20, afterUS: now)
        let changed = try config.applyingPeerClock(sample, origin: origin)
        func offset(_ value: WorkRouterConfig) -> Int64? {
            let drive = value.peering["drive"] as? [String: Any]
            let peers = drive?["peers"] as? [String: [String: Any]]
            return (peers?["hub:peer"]?["receiver_clock_offset"] as? NSNumber)?.int64Value
        }
        XCTAssertEqual(offset(changed), 7900)
        XCTAssertEqual(offset(config), -123)
        XCTAssertThrowsError(try config.applyingPeerClock(
            RuntimePeerClockSample(peer: "hub:other", instance: "live", logicalUS: 9000, beforeUS: now - 20, afterUS: now), origin: origin))
    }
}
#endif

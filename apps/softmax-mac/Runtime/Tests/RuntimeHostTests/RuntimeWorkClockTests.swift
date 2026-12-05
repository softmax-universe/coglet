import Darwin
import Foundation
import XCTest
@testable import SoftmaxRuntime
import SoftmaxAppSurface

final class RuntimeWorkClockTests: XCTestCase {
    func testRecoveredRuntimeMappingIncludesDowntimeAndRefusesRollbackOrOverflow() throws {
        let first = RuntimeWorkClockMapping(runtimeUS: 1_000, continuousUS: 10_000)
        let recovered = RuntimeWorkClockMapping(runtimeUS: 9_001_000, continuousUS: 9_010_000)
        XCTAssertEqual(try first.runtime(at: 9_020_000), 9_011_000)
        XCTAssertEqual(try recovered.runtime(at: 9_020_000), 9_011_000)
        XCTAssertThrowsError(try recovered.runtime(at: 9_009_999))
        XCTAssertThrowsError(try RuntimeWorkClockMapping(runtimeUS: UInt64.max, continuousUS: 1).runtime(at: 2))
    }

    func testInheritedClockChannelAcceptsFragmentedCurrentSample() throws {
        let pair = try RuntimeControlPair()
        let control = RuntimeMCPControl(descriptor: try pair.retainParent())
        let child = pair.child
        let finished = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            defer { finished.signal() }
            var command = [UInt8](repeating: 0, count: 5)
            guard Darwin.read(child, &command, 5) == 5, command == [0, 0, 0, 1, 67],
                  let native = try? runtimeContinuousMicros() else { return }
            var logical = UInt64(9_001_000).bigEndian
            var continuous = native.bigEndian
            let response = Data([67]) + withUnsafeBytes(of: &logical) { Data($0) }
                + withUnsafeBytes(of: &continuous) { Data($0) }
            response.withUnsafeBytes { bytes in
                _ = Darwin.write(child, bytes.baseAddress!, 3)
                usleep(10_000)
                _ = Darwin.write(child, bytes.baseAddress!.advanced(by: 3), bytes.count - 3)
            }
        }
        let mapping = try control.sampleWorkClock()
        XCTAssertEqual(mapping.runtimeUS, 9_001_000)
        XCTAssertGreaterThanOrEqual(try mapping.runtime(at: runtimeContinuousMicros()), 9_001_000)
        XCTAssertEqual(finished.wait(timeout: .now() + 1), .success)
    }

    func testClockRejectsStaleSampleAndRetiresChannel() throws {
        let pair = try RuntimeControlPair()
        let control = RuntimeMCPControl(descriptor: try pair.retainParent())
        let child = pair.child
        let finished = DispatchSemaphore(value: 0)
        let reaped = DispatchSemaphore(value: 0)
        control.setFailureHandler { reaped.signal() }
        DispatchQueue.global().async {
            defer { finished.signal() }
            var command = [UInt8](repeating: 0, count: 5)
            guard Darwin.read(child, &command, 5) == 5 else { return }
            var logical = UInt64(9_001_000).bigEndian
            var continuous = UInt64(1).bigEndian
            let response = Data([67]) + withUnsafeBytes(of: &logical) { Data($0) }
                + withUnsafeBytes(of: &continuous) { Data($0) }
            _ = response.withUnsafeBytes { Darwin.write(child, $0.baseAddress!, $0.count) }
        }
        XCTAssertThrowsError(try control.sampleWorkClock())
        XCTAssertEqual(reaped.wait(timeout: .now() + 1), .success)
        XCTAssertThrowsError(try control.sampleWorkClock(), "must not fall back to static install epoch")
        XCTAssertEqual(finished.wait(timeout: .now() + 1), .success)
    }

    func testRouterUsesCurrentHelperMappingNotInstallationEpoch() throws {
        let remote = "hub:" + String(repeating: "b", count: 64)
        let config = WorkRouterConfig(
            hubStateDir: URL(fileURLWithPath: "/unused"),
            routerBindingURL: URL(fileURLWithPath: "/unused/binding"),
            hubExecutable: URL(fileURLWithPath: "/unused/helper"),
            peering: ["links": [], "drive": ["epoch": String(repeating: "0", count: 32),
                "initial_logical_us": 1_000, "peers": [remote: ["receiver_clock_offset": -123, "addresses": ["127.0.0.1:1234"]]]]],
            lifetimeS: 60, grantTTLUS: 30_000_000, runtimeEpochAtStartUS: 1_000)
        let work = try FaceWorkProvisioning(json: JSONSerialization.data(withJSONObject: [
            "catalog_sha256": FaceWorkProvisioning.catalogPin,
            "speech_source": "surface:" + String(repeating: "c", count: 64),
            "router_source": "surface:" + String(repeating: "d", count: 64),
            "executor": "coglet:" + String(repeating: "e", count: 64), "timeout_us": 15_000_000]))
        let data = try config.buildServeConfigJSON(work: work, cogletID: "coglet:" + String(repeating: "a", count: 64),
            routerSocket: URL(fileURLWithPath: "/unused/r"),
            runtimeClock: RuntimeWorkClockMapping(runtimeUS: 9_011_000, continuousUS: 9_020_000))
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let adapter = try XCTUnwrap(value["work_adapter"] as? [String: Any])
        let peering = try XCTUnwrap(value["peering"] as? [String: Any])
        let drive = try XCTUnwrap(peering["drive"] as? [String: Any])
        XCTAssertEqual((adapter["runtime_epoch_at_start_us"] as? NSNumber)?.uint64Value, 9_011_000)
        XCTAssertEqual((drive["initial_logical_us"] as? NSNumber)?.uint64Value, 9_011_000)
        XCTAssertEqual((drive["runtime_continuous_at_sample_us"] as? NSNumber)?.uint64Value, 9_020_000)
        XCTAssertEqual((adapter["runtime_continuous_at_sample_us"] as? NSNumber)?.uint64Value, 9_020_000)
        XCTAssertNotEqual(drive["epoch"] as? String, String(repeating: "0", count: 32))
        let peers = try XCTUnwrap(drive["peers"] as? [String: Any])
        let peer = try XCTUnwrap(peers[remote] as? [String: Any])
        XCTAssertEqual((peer["receiver_clock_offset"] as? NSNumber)?.int64Value, -123,
            "a local helper sample must not invent a cross-host clock translation")
        XCTAssertThrowsError(try config.buildServeConfigJSON(work: work, cogletID: work.executor,
            routerSocket: URL(fileURLWithPath: "/unused/r"),
            runtimeClock: RuntimeWorkClockMapping(runtimeUS: 0, continuousUS: 9_020_000)))
    }
}

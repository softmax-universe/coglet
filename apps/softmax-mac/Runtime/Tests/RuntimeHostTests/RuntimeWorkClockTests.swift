import Darwin
import Foundation
import XCTest
@testable import SoftmaxRuntime
import SoftmaxAppSurface

final class RuntimeWorkClockTests: XCTestCase {
    func testOriginalWorkPinChannelBindsCurrentNativeSampleAndPreservesMCPStatus() throws {
        for command: UInt8 in [87, 84] {
        for mode in ["valid", "wrong", "wrongMarker", "stale", "refused", "offThenAttached", "duplicateAttached", "duplicateOff"] {
            let pair = try RuntimeControlPair()
            let control = RuntimeMCPControl(descriptor: try pair.retainParent())
            let child = pair.child
            let actionID = String(repeating: "1", count: 32)
            let pin = String(repeating: "2", count: 64)
            let finished = DispatchSemaphore(value: 0)
            let reaped = DispatchSemaphore(value: 0)
            control.setFailureHandler { reaped.signal() }
            let request = RuntimeMCPRequest(surface: "unused", owner: "unused", operations: [],
                catalogPin: "unused", deadlineNS: 1, socket: "/unused", token: [])
            let attempt = try control.attach(request)
            DispatchQueue.global().async {
                defer { finished.signal() }
                func readExact(_ size: Int) -> [UInt8]? {
                    var bytes = [UInt8](repeating: 0, count: size)
                    var count = 0
                    while count < size {
                        let n = bytes.withUnsafeMutableBytes { Darwin.read(child, $0.baseAddress!.advanced(by: count), size - count) }
                        guard n > 0 else { return nil }; count += n
                    }
                    return bytes
                }
                func readFrame() -> [UInt8]? {
                    guard let header = readExact(4) else { return nil }
                    let length = header.reduce(0) { ($0 << 8) | Int($1) }
                    guard length > 0, length <= 2048 else { return nil }; return readExact(length)
                }
                guard readFrame()?.first == 65,
                      readFrame() == [command] + Array("\(actionID)\(pin)".utf8),
                      let now = try? runtimeContinuousMicros() else { XCTFail("missing Work query"); return }
                var bytes = Data([65, 88]) // Preserve both queued attachment statuses.
                if mode == "offThenAttached" { bytes = Data([88, 65, 82]) }
                else if mode == "duplicateAttached" { bytes = Data([65, 65, 82]) }
                else if mode == "duplicateOff" { bytes = Data([88, 88, 82]) }
                else if mode == "refused" { bytes.append(82) }
                else {
                    bytes.append(mode == "wrongMarker" ? (command == 87 ? 84 : 87) : command)
                    bytes.append(Data(actionID.utf8))
                    bytes.append(Data((mode == "wrong" ? String(repeating: "3", count: 64) : pin).utf8))
                    bytes.append(Data(repeating: 0xaa, count: 32)); bytes.append(Data(repeating: 0xbb, count: 32))
                    var logical = UInt64(9_001_000).bigEndian
                    var continuous = (mode == "stale" ? UInt64(1) : now).bigEndian
                    bytes.append(withUnsafeBytes(of: &logical) { Data($0) })
                    bytes.append(withUnsafeBytes(of: &continuous) { Data($0) })
                }
                bytes.withUnsafeBytes { raw in
                    let first = min(5, raw.count)
                    XCTAssertEqual(Darwin.write(child, raw.baseAddress!, first), first)
                    usleep(1_000)
                    XCTAssertEqual(Darwin.write(child, raw.baseAddress!.advanced(by: first), raw.count - first), raw.count - first)
                }
            }
            func readSample() throws -> RuntimeWorkOriginSample? {
                if command == 87 { return try control.sampleWorkOrigin(actionID: actionID, actionSHA256: pin) }
                return try control.sampleWorkBinding(requestID: actionID, bindingSHA256: pin).map {
                    RuntimeWorkOriginSample(actionID: $0.requestID, actionSHA256: $0.bindingSHA256,
                        anchor: $0.anchor, instance: $0.instance, clock: $0.clock)
                }
            }
            if mode == "valid" {
                let sample = try XCTUnwrap(readSample())
                XCTAssertEqual(sample.actionID, actionID); XCTAssertEqual(sample.actionSHA256, pin)
                XCTAssertEqual(sample.anchor, String(repeating: "aa", count: 32))
                XCTAssertEqual(sample.instance, String(repeating: "bb", count: 32))
                XCTAssertEqual(sample.clock.runtimeUS, 9_001_000)
                XCTAssertEqual(try control.poll(attempt), .attached); XCTAssertEqual(try control.poll(attempt), .off)
            } else if mode == "refused" {
                XCTAssertNil(try readSample())
                XCTAssertEqual(try control.poll(attempt), .attached); XCTAssertEqual(try control.poll(attempt), .off)
            } else {
                XCTAssertThrowsError(try readSample())
                XCTAssertEqual(reaped.wait(timeout: .now() + 1), .success)
                XCTAssertEqual(try control.poll(attempt), .off)
                XCTAssertThrowsError(try control.attach(request), "malformed status must retire channel, not leak into a new attempt")
            }
            XCTAssertEqual(finished.wait(timeout: .now() + 2), .success)
        }
        }
    }

    func testDuplicateStatusAfterPollRetiresWorkQueryAndDirectPoll() throws {
        for useWorkQuery in [false, true] {
            let pair = try RuntimeControlPair()
            let control = RuntimeMCPControl(descriptor: try pair.retainParent())
            let reaped = DispatchSemaphore(value: 0)
            control.setFailureHandler { reaped.signal() }
            let request = RuntimeMCPRequest(surface: "unused", owner: "unused", operations: [],
                catalogPin: "unused", deadlineNS: 1, socket: "/unused", token: [])
            let attempt = try control.attach(request)
            let attached = Data([65])
            XCTAssertEqual(attached.withUnsafeBytes { Darwin.write(pair.child, $0.baseAddress!, $0.count) }, 1)
            XCTAssertEqual(try control.poll(attempt), .attached)
            let duplicate = Data(useWorkQuery ? [65, 82] : [65])
            XCTAssertEqual(duplicate.withUnsafeBytes { Darwin.write(pair.child, $0.baseAddress!, $0.count) }, duplicate.count)
            if useWorkQuery {
                XCTAssertThrowsError(try control.sampleWorkOrigin(actionID: String(repeating: "1", count: 32),
                    actionSHA256: String(repeating: "2", count: 64)))
            } else {
                XCTAssertThrowsError(try control.poll(attempt))
            }
            XCTAssertEqual(reaped.wait(timeout: .now() + 1), .success)
            XCTAssertEqual(try control.poll(attempt), .off)
            XCTAssertThrowsError(try control.attach(request))
        }
    }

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
        XCTAssertNil(peering["work_clock"], "historical launch must not advertise a source")
        let relayData = try config.buildServeConfigJSON(work: work, cogletID: work.executor,
            routerSocket: URL(fileURLWithPath: "/unused/r"),
            runtimeClock: RuntimeWorkClockMapping(runtimeUS: 9_011_000, continuousUS: 9_020_000), workClockRelay: true)
        let relayValue = try XCTUnwrap(JSONSerialization.jsonObject(with: relayData) as? [String: Any])
        let relayPeering = try XCTUnwrap(relayValue["peering"] as? [String: Any])
        let relayClock = try XCTUnwrap(relayPeering["work_clock"] as? [String: Any])
        XCTAssertEqual((relayClock["fd"] as? NSNumber)?.intValue, 4)
        XCTAssertEqual(relayClock["coglet"] as? String, work.executor)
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

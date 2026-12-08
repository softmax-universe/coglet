import Darwin
import Foundation
import XCTest
@testable import SoftmaxRuntime

final class RuntimeWorkClockRelayTests: XCTestCase {
    func testSpawnedHubInheritsDistinctRelayWithoutRuntimeControlReader() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let channel = try RuntimeControlPair()
        let exited = DispatchSemaphore(value: 0)
        let child = try RuntimeHelperProcess.spawn(executable: URL(fileURLWithPath: "/bin/sh"),
            arguments: ["-c", "printf R >&4"], root: root, log: root.appendingPathComponent("probe.log"),
            lockFD: nil, relayControl: channel, onExit: { _ in exited.signal() })
        defer { child.terminate(grace: 0) }
        XCTAssertNil(child.mcpControl)
        var ready = pollfd(fd: channel.parent, events: Int16(POLLIN), revents: 0)
        XCTAssertEqual(Darwin.poll(&ready, 1, 2_000), 1)
        var byte: UInt8 = 0
        XCTAssertEqual(Darwin.read(channel.parent, &byte, 1), 1)
        XCTAssertEqual(byte, 82)
        XCTAssertEqual(exited.wait(timeout: .now() + 2), .success)
    }

    func testRelayUsesExistingRuntimeControlOwnerAndReturnsExactBindingOrRefusal() throws {
        for refused in [false, true] {
            let runtime = try RuntimeControlPair()
            let hub = try RuntimeControlPair()
            let control = RuntimeMCPControl(descriptor: try runtime.retainParent())
            let relay = RuntimeWorkClockRelay(descriptor: try hub.retainParent(), control: control)
            defer { relay.close(); control.close() }
            let request = String(repeating: "1", count: 32)
            let pin = String(repeating: "2", count: 64)
            let done = DispatchSemaphore(value: 0)
            let child = runtime.child
            DispatchQueue.global().async {
                defer { done.signal() }
                var bytes = [UInt8](repeating: 0, count: 101)
                let n = Darwin.recv(child, &bytes, bytes.count, MSG_WAITALL)
                XCTAssertEqual(n, 101)
                XCTAssertEqual(Data(bytes), Data([0, 0, 0, 97, 84]) + Data((request + pin).utf8))
                do {
                    let sample = refused ? nil : RuntimeWorkBindingSample(requestID: request, bindingSHA256: pin,
                        anchor: String(repeating: "aa", count: 32), instance: String(repeating: "bb", count: 32),
                        clock: RuntimeWorkClockMapping(runtimeUS: 9_001_000, continuousUS: try runtimeContinuousMicros()))
                    let reply = try RuntimeWorkClockRelay.response(sample)
                    XCTAssertEqual(reply.withUnsafeBytes { Darwin.write(child, $0.baseAddress!, $0.count) }, reply.count)
                } catch { XCTFail("\(error)") }
            }
            relay.start()
            let frame = Data([0, 0, 0, 97, 84]) + Data((request + pin).utf8)
            XCTAssertEqual(frame.withUnsafeBytes { Darwin.write(hub.child, $0.baseAddress!, $0.count) }, frame.count)
            var timeout = timeval(tv_sec: 2, tv_usec: 0)
            XCTAssertEqual(setsockopt(hub.child, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size)), 0)
            var result = [UInt8](repeating: 0, count: refused ? 1 : 177)
            XCTAssertEqual(Darwin.recv(hub.child, &result, result.count, MSG_WAITALL), result.count)
            XCTAssertEqual(result.first, refused ? 82 : 84)
            if !refused {
                XCTAssertEqual(Data(result[1..<97]), Data((request + pin).utf8))
                XCTAssertEqual(Data(result[97..<129]), Data(repeating: 0xaa, count: 32))
                XCTAssertEqual(Data(result[129..<161]), Data(repeating: 0xbb, count: 32))
            }
            XCTAssertEqual(done.wait(timeout: .now() + 2), .success)
        }
    }

    func testRelayRejectsInvalidIdentitySerialization() throws {
        XCTAssertEqual(try RuntimeWorkClockRelay.response(nil), Data([82]))
        let sample = RuntimeWorkBindingSample(requestID: String(repeating: "1", count: 32),
            bindingSHA256: String(repeating: "2", count: 64), anchor: String(repeating: "x", count: 64),
            instance: String(repeating: "b", count: 64), clock: RuntimeWorkClockMapping(runtimeUS: 1, continuousUS: 1))
        XCTAssertThrowsError(try RuntimeWorkClockRelay.response(sample))
    }
}

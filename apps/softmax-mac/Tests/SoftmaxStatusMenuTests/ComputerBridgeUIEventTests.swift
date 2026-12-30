import XCTest
import Darwin
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class HeldCall {
    var started = false
    private var waiting: CheckedContinuation<Void, Never>?
    func perform() async -> ComputerDomainBridge.Payload {
        started = true
        await withCheckedContinuation { waiting = $0 }
        return .init(value: [:])
    }
    func release() { waiting?.resume(); waiting = nil }
}

final class ComputerBridgeUIEventTests: XCTestCase {
    private static func waitForPressure(_ signal: DispatchSemaphore) -> Bool {
        signal.wait(timeout: .now() + 1) == .success
    }
    @MainActor
    func testBackpressuredObservationEndsSessionPromptlyAndToolResultRecovers() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let held = HeldCall()
        let full = DispatchSemaphore(value: 0)
        let bridge = ComputerDomainBridge(writeEvent: { payload, fd in
            // Hold the real transport by leaving the peer unread and filling its
            // send buffer, not by throwing from a fake writer. Keep the normal
            // 20-second socket timeout so a blocking observation fails this test.
            var size: Int32 = 4096
            guard setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &size,
                             socklen_t(MemoryLayout<Int32>.size)) == 0 else {
                throw ComputerDomainBridge.WireError.invalid
            }
            // Only fixture filling changes flags; restore before the production
            // writer and before releasing the held tool result.
            let flags = fcntl(fd, F_GETFL)
            guard flags >= 0, fcntl(fd, F_SETFL, flags | O_NONBLOCK) == 0 else {
                throw ComputerDomainBridge.WireError.invalid
            }
            defer { _ = fcntl(fd, F_SETFL, flags) }
            let filler = [UInt8](repeating: 0x7e, count: 4096)
            try filler.withUnsafeBytes { bytes in
                for _ in 0..<65536 {
                    let n = Darwin.send(fd, bytes.baseAddress!, bytes.count, MSG_DONTWAIT)
                    if n < 0 {
                        guard errno == EAGAIN || errno == EWOULDBLOCK else {
                            throw ComputerDomainBridge.WireError.invalid
                        }
                        guard fcntl(fd, F_SETFL, flags) == 0 else {
                            throw ComputerDomainBridge.WireError.invalid
                        }
                        full.signal()
                        // Same per-send path used by the production event writer.
                        try ComputerDomainBridge.write(payload.value, fd: fd, nonblocking: true)
                        return
                    }
                }
                throw ComputerDomainBridge.WireError.invalid
            }
        }) { call in
            if call.value["capability"] as? String == "slow" { return await held.perform() }
            return .init(value: ["recovered": true])
        }
        defer { bridge.stop(); held.release() }
        bridge.start(root: server.root, device: "pressure")
        let peer = try await server.acceptRegistration(device: "pressure")
        defer { Darwin.close(peer) }
        try ComputerDomainBridge.write(["kind": "tool_call", "id": String(repeating: "a", count: 32),
                                        "capability": "slow", "arguments": [String: Any]()], fd: peer)
        for _ in 0..<200 where !held.started { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(held.started)
        let started = ContinuousClock.now
        bridge.sendUIEvent(surface: UUID(),
            event: try DisplayUIEvent(name: "click", payload: DisplayUIState(["value": true])))
        let backpressured = await Task.detached {
            ComputerBridgeUIEventTests.waitForPressure(full)
        }.value
        XCTAssertTrue(backpressured, "fixture must reach real socket backpressure")
        held.release() // Tool result is now ready behind the observation.
        // Do not drain the original peer: a blocking writer must not get help
        // from the test. A new registration proves shutdown/reconnect completed.
        let replacement = try await server.acceptRegistration(device: "pressure")
        defer { Darwin.close(replacement) }
        try ComputerDomainBridge.write(["kind": "tool_call", "id": String(repeating: "b", count: 32),
            "capability": "context.now", "arguments": [String: Any]()], fd: replacement)
        let result = try await Task.detached {
            ComputerDomainBridge.Payload(value: try ComputerDomainBridge.read(
                fd: replacement, deadline: Date().addingTimeInterval(1)))
        }.value
        XCTAssertEqual(result.value["kind"] as? String, "tool_result")
        XCTAssertEqual((result.value["result"] as? [String: Any])?["recovered"] as? Bool, true)
        XCTAssertLessThan(started.duration(to: .now), .seconds(2),
                          "optional observations must not wait for the 20-second send timeout")
        // The old stream ends after fixture bytes; no tool result may follow
        // a failed observation frame, even when it was already ready to send.
        let cleanEnd = await Task.detached { () -> Bool in
            var buffer = [UInt8](repeating: 0, count: 8192)
            while true {
                var ready = pollfd(fd: peer, events: Int16(POLLIN), revents: 0)
                guard Darwin.poll(&ready, 1, 1000) == 1 else { return false }
                let n = Darwin.read(peer, &buffer, buffer.count)
                if n == 0 { return true }
                guard n > 0, buffer.prefix(n).allSatisfy({ $0 == 0x7e }) else { return false }
            }
        }.value
        XCTAssertTrue(cleanEnd)
    }

    @MainActor
    func testPartialUIEventWriteEndsSessionBeforeToolResultAndReconnects() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let held = HeldCall()
        // As a send timeout does: part of the frame goes out, then the write throws.
        let bridge = ComputerDomainBridge(writeEvent: { _, fd in
            let partial: [UInt8] = [0, 0, 1]
            _ = partial.withUnsafeBytes { Darwin.write(fd, $0.baseAddress!, $0.count) }
            throw ComputerDomainBridge.WireError.invalid
        }) { _ in await held.perform() }
        defer { bridge.stop(); held.release() }
        bridge.start(root: server.root, device: "first")
        let peer = try await server.acceptRegistration(device: "first")
        defer { Darwin.close(peer) }
        try ComputerDomainBridge.write(["kind": "tool_call", "id": String(repeating: "a", count: 32),
                                        "capability": "slow", "arguments": [String: Any]()], fd: peer)
        for _ in 0..<200 where !held.started { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(held.started)

        bridge.sendUIEvent(surface: UUID(),
            event: try DisplayUIEvent(name: "click", payload: DisplayUIState(["value": true])))
        held.release()

        let received = await Task.detached { () -> [UInt8]? in
            var all: [UInt8] = []
            var buffer = [UInt8](repeating: 0, count: 64)
            while true {
                var ready = pollfd(fd: peer, events: Int16(POLLIN), revents: 0)
                guard Darwin.poll(&ready, 1, 2000) == 1 else { return nil }
                let n = Darwin.read(peer, &buffer, buffer.count)
                if n == 0 { return all }
                guard n > 0 else { return nil }
                all += buffer[0..<n]
            }
        }.value
        XCTAssertEqual(received, [0, 0, 1], "the partial frame, then end of stream and no tool result")

        let replacement = try await server.acceptRegistration(device: "first")
        Darwin.close(replacement)
    }
}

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

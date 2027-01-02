import XCTest
import Darwin
@testable import SoftmaxCore
@testable import Softmax

/// Calls named `hold` stay until released or cancelled.
@MainActor private final class HeldTools {
    private(set) var started: [String] = []
    private(set) var cancelled: [String] = []
    var released = false
    func perform(_ call: ComputerDomainBridge.Payload) async -> ComputerDomainBridge.Payload {
        let tool = call.value["capability"] as? String ?? ""
        started.append(tool)
        if call.value["arguments"] as? [String: Bool] == ["hold": true] {
            while !released, !Task.isCancelled { try? await Task.sleep(for: .milliseconds(10)) }
            if Task.isCancelled { cancelled.append(tool) }
        }
        return .init(value: ["tool": tool])
    }
}

@MainActor final class ComputerBridgeLaneTests: XCTestCase {
    private func call(_ tool: String, turn: String, hold: Bool = false, to fd: Int32) throws {
        try ComputerDomainBridge.write(["kind": "tool_call", "id": id(tool), "capability": tool,
            "turn_id": turn, "arguments": hold ? ["hold": true] : [String: Bool]()], fd: fd)
    }
    private func id(_ tool: String) -> String {
        String((Data(tool.utf8).map { String(format: "%02x", $0) }.joined() + String(repeating: "0", count: 32)).prefix(32))
    }
    private func result(_ fd: Int32) async throws -> String {
        try await Task.detached {
            let frame = try ComputerDomainBridge.read(fd: fd, deadline: Date().addingTimeInterval(2))
            return (frame["result"] as? [String: Any])?["tool"] as? String ?? ""
        }.value
    }
    private func until(_ condition: () -> Bool) async throws {
        for _ in 0..<300 where !condition() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(condition())
    }

    func testASlowShellCallHoldsUpNeitherTheBrowserNorTheGui() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let tools = HeldTools()
        let bridge = ComputerDomainBridge { await tools.perform($0) }
        defer { tools.released = true; bridge.stop() }
        bridge.start(root: server.root, device: "first")
        let peer = try await server.acceptRegistration(device: "first")
        defer { Darwin.close(peer) }
        try call("shell.exec", turn: "t", hold: true, to: peer)
        try call("fs.read", turn: "t", to: peer)
        let beside = try await result(peer)
        XCTAssertEqual(beside, "fs.read")
        try call("macos.step", turn: "t", hold: true, to: peer)
        try await until { tools.started.contains("macos.step") }
        try call("window.arrange", turn: "t", to: peer)
        try call("browser.open", turn: "t", to: peer)
        let browser = try await result(peer)
        XCTAssertEqual(browser, "browser.open")
        XCTAssertFalse(tools.started.contains("window.arrange"), "calls that change the screen take turns")
        tools.released = true
        var rest: [String] = []
        for _ in 0..<3 { rest.append(try await result(peer)) }
        XCTAssertEqual(Set(rest), ["shell.exec", "macos.step", "window.arrange"])
        XCTAssertLessThan(rest.firstIndex(of: "macos.step")!, rest.firstIndex(of: "window.arrange")!)
    }

    func testACancelFrameStopsOnlyItsTurnAndKeepsTheSession() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let tools = HeldTools()
        let bridge = ComputerDomainBridge { await tools.perform($0) }
        defer { tools.released = true; bridge.stop() }
        bridge.start(root: server.root, device: "first")
        let peer = try await server.acceptRegistration(device: "first")
        defer { Darwin.close(peer) }
        try call("shell.exec", turn: "old", hold: true, to: peer)
        try call("macos.step", turn: "old", hold: true, to: peer)
        try call("window.arrange", turn: "old", to: peer)
        try call("applescript.run", turn: "new", hold: true, to: peer)
        try await until { tools.started.count == 3 }
        try ComputerDomainBridge.write(["kind": "cancel", "turn_id": "old"], fd: peer)
        try await until { tools.cancelled.count == 2 }
        XCTAssertEqual(Set(tools.cancelled), ["shell.exec", "macos.step"])
        // No result for a cancelled call, and the same connection still answers.
        try call("context.now", turn: "new", to: peer)
        let next = try await result(peer)
        XCTAssertEqual(next, "context.now")
        XCTAssertFalse(tools.started.contains("window.arrange"), "a waiting call of that turn never starts")
        tools.released = true
        let kept = try await result(peer)
        XCTAssertEqual(kept, "applescript.run")
    }
}

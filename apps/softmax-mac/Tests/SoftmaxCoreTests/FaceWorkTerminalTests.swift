import XCTest
@testable import SoftmaxCore

@MainActor private final class TerminalWorkTransport: RealtimeVoiceTransport {
    var results: [(String, [String: Any])] = []
    var injected: [String] = []
    func toolResult(call nativeCall: String, output: [String: Any]) { results.append((nativeCall, output)) }
    func inject(text: String) { injected.append(text) }
}

@MainActor final class FaceWorkTerminalTests: XCTestCase {
    func testEveryTerminalStatusCompletesExactProviderFunctionOnceWithoutInjection() {
        for status in ["succeeded", "failed"] {
            let transport = TerminalWorkTransport()
            let live = FaceWorkBridge(transport: transport)
            XCTAssertTrue(live.workResult(call: "exact-call", status: status, value: ["message": "verified receipt"]))
            XCTAssertFalse(live.workResult(call: "exact-call", status: status, value: [:]))
            XCTAssertEqual(transport.results.count, 1)
            XCTAssertEqual(transport.results.first?.0, "exact-call")
            XCTAssertEqual(transport.results.first?.1["status"] as? String, status)
            XCTAssertTrue(transport.injected.isEmpty)
        }
    }
    func testWorkingAndStartedAreNotTerminalAndDoNotConsumeCompletion() {
        let transport = TerminalWorkTransport(), bridge = FaceWorkBridge(transport: transport)
        XCTAssertFalse(bridge.workResult(call: "call", status: "working", value: [:]))
        XCTAssertFalse(bridge.workResult(call: "call", status: "started", value: [:]))
        XCTAssertTrue(transport.results.isEmpty)
        XCTAssertFalse(bridge.workResult(call: "call", status: "needs_help", value: [:]))
        XCTAssertFalse(bridge.workResult(call: "call", status: "cancelled", value: [:]))
        XCTAssertTrue(bridge.workResult(call: "call", status: "failed", value: ["code": "unavailable"]))
        XCTAssertEqual(transport.results.count, 1)
    }
}

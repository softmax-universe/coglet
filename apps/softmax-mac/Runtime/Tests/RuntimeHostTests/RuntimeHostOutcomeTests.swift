import CogletSurface
import CogletTypes
import Combine
import Foundation
@testable import SoftmaxRuntime
import XCTest

/// What `RuntimeHost.actions` says about completed actions. No runtime process is
/// needed: actions are admitted and delivered by hand.
@MainActor final class RuntimeHostOutcomeTests: XCTestCase {
    private func makeHost() -> RuntimeHost {
        let host = RuntimeHost(directory: FileManager.default.temporaryDirectory
            .appendingPathComponent("runtime-outcome-" + UUID().uuidString))
        host.output.resume()
        return host
    }

    private func admitted(_ host: RuntimeHost, _ index: Int, deadline: UInt64 = .max) throws -> RuntimeAction {
        let action = RuntimeAction(action: .record([("capability", .text("speech.speak_chunk")),
            ("coglet", .text("coglet:echo")), ("id", .text(String(index))),
            ("args", .record([("text", .text("hello"))])), ("deadline", .unsigned(deadline))]), epoch: 1)
        try host.output.admit(action)
        return action
    }

    func testRefusedAndLateActionsCarryTheirCode() throws {
        let host = makeHost()
        var rendered: [String] = []
        host.onAction = { [unowned host] action in
            rendered.append(action.id)
            host.complete(action, error: "invalid_argument")
        }
        host.deliver([try admitted(host, 0), try admitted(host, 1, deadline: 1)])
        XCTAssertEqual(rendered, ["0"], "a late action never reaches the renderer")
        XCTAssertEqual(host.actions.map(\.id), ["0", "1"])
        XCTAssertEqual(host.actions.map(\.errorCode), ["invalid_argument", "deadline_exceeded"])
        XCTAssertNotNil(host.actions.last?.observedAt)
        host.onAction = nil
        host.deliver([try admitted(host, 2)])
        XCTAssertEqual(host.actions.last?.errorCode, "unavailable", "no renderer")
    }

    func testLaterRefusalIsPublishedAndOnlyTheFirstReceiptCounts() throws {
        let host = makeHost()
        host.onAction = { _ in }
        let refused = try admitted(host, 0), played = try admitted(host, 1)
        host.deliver([refused, played])
        XCTAssertEqual(host.actions.map(\.errorCode), [nil, nil], "pending is not a failure")
        var changes = 0
        let observation = host.objectWillChange.sink { changes += 1 }
        defer { observation.cancel() }
        host.complete(refused, error: "conflict")
        XCTAssertEqual(changes, 1)
        host.complete(played)
        host.complete(played, error: "unavailable")
        host.complete(refused)
        XCTAssertEqual(host.actions.map(\.errorCode), ["conflict", nil])
        XCTAssertEqual(changes, 1)
    }

    func testLocalStopMarksOnlyPendingActionsCancelled() throws {
        let host = makeHost()
        host.onAction = { _ in }
        let played = try admitted(host, 0), pending = try admitted(host, 1)
        host.deliver([played, pending])
        host.complete(played)
        host.cancelOutput()
        host.complete(pending)
        XCTAssertEqual(host.actions.map(\.errorCode), [nil, "cancelled"])
    }

    func testLateActionsStayWithinTheCap() throws {
        let host = makeHost()
        for index in 0..<130 {
            host.deliver([try admitted(host, index, deadline: 1)])
            _ = host.output.drain()
        }
        XCTAssertEqual(host.actions.count, 128)
        XCTAssertEqual(host.actions.first?.id, "2")
        XCTAssertTrue(host.actions.allSatisfy { $0.errorCode == "deadline_exceeded" })
    }
}

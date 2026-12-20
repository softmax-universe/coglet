import CogletTypes
import XCTest
@testable import SoftmaxAppSurface

final class ConversationSendCommandTests: XCTestCase {
    @MainActor func testAdapterSendWaitsAndReportsDeliveryOutcome() async throws {
        for succeeds in [false, true] {
            var completion: CheckedContinuation<Void, any Error>?
            var cleared = false, returned = false
            let registry = ControlRegistry(revision: 0, currentRoute: { _ in "chat" })
            try registry.mount(id: "chat.send", window: "chat", route: "chat", role: "button", label: "Send",
                verbs: ["press"], value: { .map([.init("kind", .text("none"))]) }, invokeAsync: { _, context in
                    try await ConversationSendCommand.run(context: context, deliver: {
                        try await withCheckedThrowingContinuation { completion = $0 }
                    }, didDeliver: { cleared = true })
                }, invoke: { _ in XCTFail("Send must not use synchronous admission") })
            let request = try registry.prepare(.map([.init("window", .text("chat")), .init("control", .text("chat.send")), .init("verb", .text("press"))]), sensitive: false)
            let task = Task { try await registry.performAsync(request, authorized: { true }); returned = true }
            for _ in 0..<10_000 { if completion != nil { break }; await Task.yield() }
            guard let completion else { task.cancel(); XCTFail("Delivery did not start"); return }
            XCTAssertFalse(returned); XCTAssertFalse(cleared)
            if succeeds { completion.resume() } else { completion.resume(throwing: ControlRegistryFailure.unavailable) }
            do { try await task.value; XCTAssertTrue(succeeds) }
            catch { XCTAssertFalse(succeeds); XCTAssertEqual(error as? ControlRegistryFailure, .unavailable) }
            XCTAssertEqual(returned, succeeds); XCTAssertEqual(cleared, succeeds)
        }
    }
}

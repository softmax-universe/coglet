import AppKit
import SoftmaxCore
import UniformTypeIdentifiers
import XCTest
@testable import Softmax

@MainActor final class WhiteboardDragTests: XCTestCase {
    private final class Counter: @unchecked Sendable {
        let lock = NSLock()
        private var count = 0
        func increment() { lock.withLock { count += 1 } }
        var value: Int { lock.withLock { count } }
    }

    func testProviderConstructionAndAbandonedDragDoNotRender() {
        let calls = Counter()
        for png in [false, true] {
            var provider: NSItemProvider? = WhiteboardDragExport(board: DisplayWhiteboard(), png: png) { _, _ in
                calls.increment(); return Data()
            }.provider()
            XCTAssertEqual(provider?.registeredTypeIdentifiers, [png ? UTType.png.identifier : UTType.svg.identifier])
            XCTAssertEqual(provider?.suggestedName, png ? "Whiteboard.png" : "Whiteboard.svg")
            provider = nil // Drag abandoned before any destination asks for bytes.
        }
        XCTAssertEqual(calls.value, 0)
    }

    func testHeldRenderAllowsMainActorEditsAndConcurrentRequestsShareWork() async throws {
        let entered = expectation(description: "worker entered")
        let done = expectation(description: "both requests complete")
        done.expectedFulfillmentCount = 2
        let gate = DispatchSemaphore(value: 0)
        let calls = Counter()
        let session = WhiteboardSession(DisplayWhiteboard())
        let item = WhiteboardDragExport(board: session.board, png: true) { _, _ in
            XCTAssertFalse(Thread.isMainThread)
            calls.increment(); entered.fulfill()
            guard gate.wait(timeout: .now() + 3) == .success else { XCTFail("main actor stalled"); return nil }
            return Data([42])
        }
        item.load { data, error in XCTAssertEqual(data, Data([42])); XCTAssertNil(error); done.fulfill() }
        await fulfillment(of: [entered], timeout: 1)
        let heartbeat = expectation(description: "main actor heartbeat")
        Task { @MainActor in
            try session.apply([.step(12)])
            heartbeat.fulfill()
        }
        await fulfillment(of: [heartbeat], timeout: 1)
        XCTAssertEqual(session.board.step, 12)
        item.load { data, error in XCTAssertEqual(data, Data([42])); XCTAssertNil(error); done.fulfill() }
        gate.signal()
        await fulfillment(of: [done], timeout: 2)
        let cached = expectation(description: "cached")
        item.load { data, error in XCTAssertEqual(data, Data([42])); XCTAssertNil(error); cached.fulfill() }
        await fulfillment(of: [cached], timeout: 1)
        XCTAssertEqual(calls.value, 1)
    }

    func testCancellationIsTerminalAndDiscardsHeldRender() async {
        let entered = expectation(description: "entered")
        let returned = expectation(description: "returned")
        let cancelled = expectation(description: "cancelled exactly once")
        let repeated = expectation(description: "no restart")
        let gate = DispatchSemaphore(value: 0), calls = Counter()
        let item = WhiteboardDragExport(board: DisplayWhiteboard(), png: false) { _, _ in
            calls.increment(); entered.fulfill()
            _ = gate.wait(timeout: .now() + 3)
            returned.fulfill()
            return Data([1])
        }
        let progress = item.load { data, error in
            XCTAssertNil(data); XCTAssertEqual((error as? CocoaError)?.code, .userCancelled)
            cancelled.fulfill()
        }
        await fulfillment(of: [entered], timeout: 1)
        progress.cancel()
        await fulfillment(of: [cancelled], timeout: 1)
        item.load { data, error in
            XCTAssertNil(data); XCTAssertEqual((error as? CocoaError)?.code, .userCancelled); repeated.fulfill()
        }
        gate.signal()
        await fulfillment(of: [returned, repeated], timeout: 2)
        XCTAssertEqual(calls.value, 1)
    }

    func testCancellingOneRequestDoesNotCancelAnotherAndPendingRequestsAreBounded() async {
        let entered = expectation(description: "render entered")
        let gate = DispatchSemaphore(value: 0)
        let item = WhiteboardDragExport(board: DisplayWhiteboard(), png: true) { _, _ in
            entered.fulfill()
            _ = gate.wait(timeout: .now() + 3)
            return Data([7])
        }
        let cancelled = expectation(description: "one cancelled")
        let first = item.load { data, error in XCTAssertNil(data); XCTAssertNotNil(error); cancelled.fulfill() }
        await fulfillment(of: [entered], timeout: 1)
        let finished = expectation(description: "remaining consumers")
        finished.expectedFulfillmentCount = 15
        for _ in 0..<15 {
            item.load { data, error in XCTAssertEqual(data, Data([7])); XCTAssertNil(error); finished.fulfill() }
        }
        let bounded = expectation(description: "excess consumer refused")
        item.load { data, error in XCTAssertNil(data); XCTAssertNotNil(error); bounded.fulfill() }
        first.cancel()
        gate.signal()
        await fulfillment(of: [cancelled, bounded, finished], timeout: 2)
    }

    func testFailureIsCachedAndInvalidSnapshotNeverRenders() async {
        for invalid in [false, true] {
            let calls = Counter()
            let item = WhiteboardDragExport(board: DisplayWhiteboard(step: invalid ? -1 : 1000), png: true) { _, _ in
                calls.increment(); return nil
            }
            for _ in 0..<2 {
                let failed = expectation(description: "failure")
                item.load { data, error in XCTAssertNil(data); XCTAssertNotNil(error); failed.fulfill() }
                await fulfillment(of: [failed], timeout: 1)
            }
            XCTAssertEqual(calls.value, invalid ? 0 : 1)
        }
    }

    func testRequestedFormatsUseCapturedBoardAfterEditsAndRelease() async throws {
        for png in [false, true] {
            let board = DisplayWhiteboard(elements: [.init(id: "old", kind: .sticky,
                points: [.init(-10, -20)], text: "Captured board")], step: 8, highlighted: ["old"])
            let session = WhiteboardSession(board)
            let provider = WhiteboardDragExport(board: session.board, png: png).provider()
            try session.apply([.clear, .put(.init(kind: .label, points: [.init(500, 600)], text: "Later edit"))])
            session.release()
            let expected = await Task.detached { png ? WhiteboardPainter.png(board) : WhiteboardExport.svg(board) }.value
            let loaded = expectation(description: "destination receives captured bytes")
            provider.loadDataRepresentation(forTypeIdentifier: png ? UTType.png.identifier : UTType.svg.identifier) { data, error in
                XCTAssertNil(error); XCTAssertEqual(data, expected)
                if png {
                    XCTAssertNotNil(data.flatMap(NSBitmapImageRep.init(data:)))
                } else {
                    let svg = String(decoding: data ?? Data(), as: UTF8.self)
                    XCTAssertTrue(svg.contains("Captured")); XCTAssertFalse(svg.contains("Later edit"))
                }
                loaded.fulfill()
            }
            await fulfillment(of: [loaded], timeout: 5)
        }
    }
}

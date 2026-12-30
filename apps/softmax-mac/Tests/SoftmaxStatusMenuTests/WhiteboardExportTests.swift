import AppKit
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor final class WhiteboardExportTests: XCTestCase {
    private func window() -> NSWindow {
        _ = NSApplication.shared
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300),
                              styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        return window
    }

    func testHeldSheetAllowsHeartbeatAndOrdinaryEditAndCancelDoesNoWork() async throws {
        let window = window()
        defer { window.close() }
        let session = WhiteboardSession(DisplayWhiteboard())
        var finish: (@MainActor (URL?) -> Void)?
        var reports: [String] = []
        let saver = WhiteboardSaveController(present: { panel, parent, completion in
            XCTAssertTrue(parent === window)
            XCTAssertEqual(panel.allowedContentTypes, [.png])
            finish = completion
        }, render: { _, _ in XCTFail("Cancellation must not render"); return nil },
           write: { _, _ in XCTFail("Cancellation must not write") })
        saver.attach(window)
        saver.save(session: session, png: true) { reports.append($0) }
        XCTAssertNotNil(finish)
        let heartbeat = expectation(description: "main actor heartbeat while sheet is held")
        Task { @MainActor in
            try session.apply([.step(12)], user: true)
            heartbeat.fulfill()
        }
        await fulfillment(of: [heartbeat], timeout: 1)
        XCTAssertEqual(session.board.step, 12)
        finish?(nil)
        await Task.yield()
        XCTAssertTrue(reports.isEmpty)
    }

    func testCloseOrReleaseBeforePanelCompletionDoesNoWork() {
        for close in [false, true] {
            let window = window()
            defer { window.close() }
            let session = WhiteboardSession(DisplayWhiteboard())
            var finish: (@MainActor (URL?) -> Void)?
            let saver = WhiteboardSaveController(present: { _, _, completion in finish = completion },
                render: { _, _ in XCTFail("Stale panel must not render"); return nil },
                write: { _, _ in XCTFail("Stale panel must not write") })
            saver.attach(window)
            saver.save(session: session, png: false) { _ in XCTFail("Stale result") }
            if close { window.close() } else { session.release() }
            finish?(URL(fileURLWithPath: "/unused.svg"))
        }
    }

    private actor RenderGate {
        var continuation: CheckedContinuation<Data?, Never>?
        var finished = false
        func hold() async -> Data? {
            if finished { return Data([1]) }
            return await withCheckedContinuation { continuation = $0 }
        }
        func finish() { finished = true; continuation?.resume(returning: Data([1])); continuation = nil }
    }

    func testClosingDuringHeldRenderPreventsWriteAndReport() async {
        let window = window()
        let session = WhiteboardSession(DisplayWhiteboard())
        let gate = RenderGate()
        let entered = expectation(description: "render entered")
        let completed = expectation(description: "render returned")
        let saver = WhiteboardSaveController(present: { _, _, completion in
            completion(URL(fileURLWithPath: "/unused.png"))
        }, render: { _, _ in
            entered.fulfill()
            let data = await gate.hold()
            completed.fulfill()
            return data
        }, write: { _, _ in XCTFail("Closed whiteboard must not write") })
        saver.attach(window)
        saver.save(session: session, png: true) { _ in XCTFail("Closed whiteboard must not report") }
        await fulfillment(of: [entered], timeout: 1)
        window.close()
        await gate.finish()
        await fulfillment(of: [completed], timeout: 1)
        await saver.operation?.value
    }

    func testReleaseDuringHeldWriteSuppressesCompletion() async {
        let window = window()
        defer { window.close() }
        let session = WhiteboardSession(DisplayWhiteboard())
        let gate = RenderGate()
        let entered = expectation(description: "write entered")
        let saver = WhiteboardSaveController(present: { _, _, completion in
            completion(URL(fileURLWithPath: "/unused.svg"))
        }, render: { _, _ in Data([1]) }, write: { _, _ in
            entered.fulfill()
            _ = await gate.hold()
        })
        saver.attach(window)
        saver.save(session: session, png: false) { _ in XCTFail("Released session must not report") }
        await fulfillment(of: [entered], timeout: 1)
        session.release()
        await gate.finish()
        await saver.operation?.value
    }

    func testWriteFailureIsNotReportedAsSuccess() async {
        let window = window()
        defer { window.close() }
        let session = WhiteboardSession(DisplayWhiteboard())
        let reported = expectation(description: "failure reported")
        let saver = WhiteboardSaveController(present: { _, _, completion in
            completion(URL(fileURLWithPath: "/unused.svg"))
        }, render: { _, png in XCTAssertFalse(png); return Data([1]) },
           write: { _, _ in throw CocoaError(.fileWriteNoPermission) })
        saver.attach(window)
        saver.save(session: session, png: false) {
            XCTAssertTrue($0.hasPrefix("Could not save export:"))
            XCTAssertNotEqual($0, "Export saved.")
            reported.fulfill()
        }
        await fulfillment(of: [reported], timeout: 1)
    }

    func testPrivateBitmapPreservesBoundsAndFormats() async throws {
        let board = DisplayWhiteboard(elements: [.init(kind: .box,
            points: [.init(-10, -20), .init(10000, 8000)])])
        let data = await Task.detached { WhiteboardPainter.png(board) }.value
        let bitmap = try XCTUnwrap(NSBitmapImageRep(data: XCTUnwrap(data)))
        XCTAssertLessThanOrEqual(max(bitmap.pixelsWide, bitmap.pixelsHigh), 4096)
        XCTAssertGreaterThan(bitmap.pixelsWide, 0)
        XCTAssertGreaterThan(bitmap.pixelsHigh, 0)
        XCTAssertNotNil(WhiteboardExport.svg(board))
    }
}

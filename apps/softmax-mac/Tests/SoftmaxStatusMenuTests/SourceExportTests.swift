import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class SourceExportTests: XCTestCase {
    private func window() -> NSWindow {
        _ = NSApplication.shared
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300),
                              styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        return window
    }

    /// Deliberately synchronous: proves a blocked destination cannot occupy MainActor.
    private final class HeldWriter: @unchecked Sendable {
        let entered: XCTestExpectation
        private let gate = DispatchSemaphore(value: 0)
        init(_ entered: XCTestExpectation) { self.entered = entered }
        func write(_ text: String, _ url: URL) throws {
            XCTAssertFalse(Thread.isMainThread)
            XCTAssertEqual(text, "first tail\n")
            entered.fulfill()
            guard gate.wait(timeout: .now() + 5) == .success else {
                XCTFail("Writer was not released"); return
            }
            throw CocoaError(.fileWriteNoPermission)
        }
        func finish() { gate.signal() }
    }

    func testStreamingSnapshotAndMainActorStayResponsiveDuringHeldWrite() async throws {
        let window = window()
        defer { window.close() }
        var log = DisplayLog(); try log.append("first tail\n")
        let session = SourceSurfaceSession(content: .log(log))
        var finish: (@MainActor (URL?) -> Void)?
        var presentations = 0
        let entered = expectation(description: "blocking writer entered off main")
        let writer = HeldWriter(entered)
        defer { writer.finish() }
        let saver = SourceExportController(present: { panel, parent, completion in
            XCTAssertTrue(parent === window)
            XCTAssertEqual(panel.nameFieldStringValue, "display.txt")
            presentations += 1
            finish = completion
        }, write: writer.write)
        saver.attach(window)
        saver.export(text: session.text)
        try log.append("later tail\n"); session.content = .log(log)
        saver.export(text: session.text)
        XCTAssertEqual(presentations, 1)
        finish?(URL(fileURLWithPath: "/unused.txt"))
        // A duplicate presenter callback must not launch a second write.
        finish?(URL(fileURLWithPath: "/unused-again.txt"))
        await fulfillment(of: [entered], timeout: 1)
        let heartbeat = expectation(description: "main actor heartbeat")
        Task { @MainActor in
            XCTAssertTrue(saver.pending)
            try log.append("still responsive\n"); session.content = .log(log)
            heartbeat.fulfill()
        }
        await fulfillment(of: [heartbeat], timeout: 1)
        saver.export(text: "duplicate")
        XCTAssertEqual(presentations, 1)
        writer.finish()
        await saver.operation?.value
        XCTAssertFalse(saver.pending)
        XCTAssertNotNil(saver.error)
        saver.export(text: session.text)
        XCTAssertEqual(presentations, 2, "A write failure must allow retry")
        XCTAssertNil(saver.error)
        finish?(nil)
        XCTAssertFalse(saver.pending)
    }

    func testDefaultWriterSavesUTF8SnapshotAndAllowsNextExport() async throws {
        let window = window()
        defer { window.close() }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appendingPathComponent("display.txt")
        let saver = SourceExportController(present: { _, _, completion in completion(url) })
        saver.attach(window)
        saver.export(text: "let greeting = 雪🙂\n")
        await saver.operation?.value
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), "let greeting = 雪🙂\n")
        XCTAssertNil(saver.error)
        XCTAssertFalse(saver.pending)
        saver.export(text: "replacement")
        await saver.operation?.value
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), "replacement")
    }

    func testCancelAndStalePanelCallbackDoNoIO() {
        let window = window()
        defer { window.close() }
        var finish: (@MainActor (URL?) -> Void)?
        let saver = SourceExportController(present: { _, _, completion in finish = completion },
            write: { _, _ in XCTFail("Cancellation must not write") })
        saver.attach(window)
        saver.export(text: "snapshot")
        finish?(nil)
        XCTAssertFalse(saver.pending)
        finish?(URL(fileURLWithPath: "/unused.txt"))
        XCTAssertNil(saver.operation)
        saver.export(text: "retry")
        XCTAssertTrue(saver.pending)
        saver.retire()
        finish?(URL(fileURLWithPath: "/unused.txt"))
        XCTAssertNil(saver.operation)
    }

    func testCloseRetiresRealSheetAndLateAcceptance() {
        let window = window()
        var finish: (@MainActor (URL?) -> Void)?
        var panel: NSSavePanel?
        let saver = SourceExportController(present: { sheet, parent, completion in
            panel = sheet
            finish = completion
            sheet.beginSheetModal(for: parent) { _ in }
        }, write: { _, _ in XCTFail("Closed panel must not write") })
        saver.attach(window)
        saver.export(text: "snapshot")
        XCTAssertTrue(panel?.sheetParent === window)
        window.close()
        XCTAssertNil(panel?.sheetParent)
        XCTAssertFalse(saver.pending)
        finish?(URL(fileURLWithPath: "/unused.txt"))
        XCTAssertNil(saver.operation)
        XCTAssertNil(saver.error)
    }

    func testCloseAndWindowReplacementFenceStartedWriteErrors() async {
        for replace in [false, true] {
            let original = window(), replacement = window()
            defer { original.close(); replacement.close() }
            let entered = expectation(description: "writer started")
            let writer = HeldWriter(entered)
            defer { writer.finish() }
            let saver = SourceExportController(present: { _, _, completion in
                completion(URL(fileURLWithPath: "/unused.txt"))
            }, write: writer.write)
            saver.attach(original)
            saver.export(text: "first tail\n")
            let operation = saver.operation
            await fulfillment(of: [entered], timeout: 1)
            if replace { saver.attach(replacement) } else { original.close() }
            writer.finish()
            await operation?.value
            XCTAssertNil(saver.error)
            XCTAssertFalse(saver.pending)
        }
    }

    func testHostedViewUsesItsOwnWindowAndSessionReleaseRetiresExport() {
        let original = window(), unrelated = window()
        defer { original.close(); unrelated.close() }
        let session = SourceSurfaceSession(content: .code(DisplayCode(text: "hello", language: "plain")))
        original.contentView = NSHostingView(rootView: SourceSurfaceView(session: session))
        original.orderBack(nil)
        original.contentView?.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
        unrelated.makeKeyAndOrderFront(nil)
        session.exporter.export(text: session.text)
        XCTAssertNotNil(original.attachedSheet)
        XCTAssertNil(unrelated.attachedSheet)
        session.release()
        XCTAssertNil(original.attachedSheet)
        XCTAssertFalse(session.exporter.pending)
    }
}

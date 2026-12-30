import AppKit
import CoreText
import PDFKit
@testable import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class PDFSurfaceLayoutTests: XCTestCase {
    private func fixture() throws -> URL {
        let data = NSMutableData()
        let consumer = try XCTUnwrap(CGDataConsumer(data: data))
        var box = CGRect(x: 0, y: 0, width: 400, height: 500)
        let context = try XCTUnwrap(CGContext(consumer: consumer, mediaBox: &box, nil))
        for _ in 0..<2 {
            context.beginPDFPage(nil)
            let text = NSAttributedString(string: "Hello PDF world", attributes: [.font: NSFont.systemFont(ofSize: 18)])
            let line = CTLineCreateWithAttributedString(text)
            context.textPosition = CGPoint(x: 30, y: 400)
            CTLineDraw(line, context)
            context.endPDFPage()
        }
        context.closePDF()
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".pdf")
        try (data as Data).write(to: url)
        addTeardownBlock { try FileManager.default.removeItem(at: url) }
        return url
    }
    func testSearchCalloutsPageSelectionAndRelease() throws {
        let url = try fixture(), session = PDFSurfaceSession(url: url, policy: .init(allowedFolders: [url]))
        XCTAssertNil(session.error)
        XCTAssertEqual(session.apply(.init(search: "hello", callout: "Look here"))?.matches, 2)
        XCTAssertEqual(session.document?.page(at: 0)?.annotations.count, 1)
        XCTAssertEqual(session.apply(.init(page: 2))?.page, 2)
        XCTAssertNil(session.apply(.init(page: 3)))
        session.view.setCurrentSelection(session.document?.page(at: 0)?.selection(for: NSRange(location: 0, length: 5)), animate: false)
        XCTAssertEqual(session.snapshot()?.selection, "Hello")
        XCTAssertEqual(session.apply(.init(search: ""))?.matches, 0)
        XCTAssertEqual(session.document?.page(at: 0)?.annotations.count, 0)
        // Exercise the protocol witness on NSObject, not just the concrete method.
        let prepared: any DisplayPreparedPDF = session
        XCTAssertNotNil(prepared.snapshot())
        prepared.dispose(); prepared.dispose()
        XCTAssertNil(session.document); XCTAssertNil(session.view.document)
        XCTAssertNil(session.snapshot()); XCTAssertNil(session.apply(.init(page: 1)))
    }
    private func encryptedFixture(userPassword: String) throws -> URL {
        let source = try fixture()
        let document = try XCTUnwrap(PDFDocument(url: source))
        let data = try XCTUnwrap(document.dataRepresentation(options: [
            PDFDocumentWriteOption.ownerPasswordOption: "fixture-owner",
            PDFDocumentWriteOption.userPasswordOption: userPassword]))
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".pdf")
        try data.write(to: url)
        addTeardownBlock { try FileManager.default.removeItem(at: url) }
        return url
    }
    func testEncryptedInitiallyUnlockedPDFIsRejected() throws {
        let url = try encryptedFixture(userPassword: "")
        let document = try XCTUnwrap(PDFDocument(url: url))
        XCTAssertTrue(document.isEncrypted)
        XCTAssertFalse(document.isLocked, "Empty user password fixture must open unlocked")
        let session = PDFSurfaceSession(url: url, policy: .init(allowedFolders: [url]))
        XCTAssertNotNil(session.error)
        XCTAssertNil(session.document); XCTAssertNil(session.snapshot())
        session.dispose()
    }
    func testFailedNativePDFShowAtCapDoesNotEvictOrReplaceSnapshot() async throws {
        let valid = try fixture(), locked = try encryptedFixture(userPassword: "fixture-user")
        XCTAssertTrue(try XCTUnwrap(PDFDocument(url: locked)).isLocked)
        let malformed = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".pdf")
        try Data("%PDF-1.7\nnot a document".utf8).write(to: malformed)
        defer { try? FileManager.default.removeItem(at: malformed) }
        let host = AppKitDisplaySurfaceHost()
        let manager = DisplaySurfaceManager(host: host, policy: .init(allowedFolders: [valid, locked, malformed]))
        host.policyProvider = { manager.policy }
        defer { manager.closeAll() }
        let first = try manager.open(.pdf(valid))
        let original = try XCTUnwrap(manager.windows[first] as? AppKitDisplaySurfaceWindow)
        let session = try XCTUnwrap(original.pdfSession)
        let document = try XCTUnwrap(session.document)
        _ = session.apply(.init(page: 2, search: "Hello", callout: "Keep"))
        session.view.setCurrentSelection(document.page(at: 0)?.selection(for: NSRange(location: 0, length: 5)), animate: false)
        let state = session.snapshot()
        for _ in 1..<DisplaySurfaceManager.maxSurfaces { try manager.open(.text("Keep")) }
        let before = manager.list()
        let tools = DisplayTools(surfaces: manager)
        let show = try XCTUnwrap(tools.toolSet.tools.first { $0.name == "display.show_pdf" })
        for (url, page) in [(malformed, 1), (locked, 1), (valid, 3)] {
            let result = try await show.perform(["url": url.absoluteString, "page": page])
            XCTAssertEqual(result["error"] as? String, "Denied")
            XCTAssertEqual(manager.list(), before)
            XCTAssertTrue(session.document === document)
            XCTAssertNotNil(original.window)
            XCTAssertEqual(session.snapshot(), state)
            XCTAssertEqual(document.page(at: 0)?.annotations.count, 1)
        }
    }
    func testMinimumGeometryAtTextSizesAndAppearances() throws {
        let url = try fixture()
        for scale in [1.0, 1.6] {
            for dark in [false, true] {
                for sidebar in [DisplayPDFUpdate.Sidebar.none, .outline, .thumbnails] {
                    let session = PDFSurfaceSession(url: url, policy: .init(allowedFolders: [url]))
                    _ = session.apply(.init(sidebar: sidebar))
                    let host = NSHostingView(rootView: PDFSurfaceView(session: session).modifier(SoftmaxTheme())
                        .environment(\.softmaxTextScale, scale).environment(\.colorScheme, dark ? .dark : .light))
                    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 480),
                                          styleMask: [.borderless], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.contentView = host; window.orderBack(nil)
                    host.frame = NSRect(x: 0, y: 0, width: 320, height: 480)
                    host.layoutSubtreeIfNeeded()
                    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
                    let frame = session.view.convert(session.view.bounds, to: host)
                    XCTAssertGreaterThan(frame.height, 40); XCTAssertGreaterThan(frame.width, 100)
                    XCTAssertTrue(host.bounds.insetBy(dx: -1, dy: -1).contains(frame), "PDF clipped: \(frame)")
                    for control in descendants(host).filter({ $0 is NSButton || $0 is NSTextField }) where !control.isHidden {
                        let rect = control.convert(control.bounds, to: host)
                        // Ignore PDFKit's internal scrolled page widgets.
                        if control.isDescendant(of: session.view) { continue }
                        XCTAssertTrue(host.bounds.insetBy(dx: -1, dy: -1).contains(rect), "Chrome clipped: \(rect)")
                    }
                    session.dispose(); window.contentView = nil; window.close()
                }
            }
        }
    }
    func testWindowCloseReleasesDocument() throws {
        let url = try fixture()
        let window = AppKitDisplaySurfaceWindow(id: UUID(), content: .pdf(url), title: "PDF",
            policy: .init(allowedFolders: [url]), after: nil, onClosed: { _ in })
        let session = try XCTUnwrap(window.pdfSession)
        XCTAssertNotNil(session.document)
        window.close()
        XCTAssertNil(session.document); XCTAssertNil(session.view.document)
    }
    private func descendants(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(descendants) }
}

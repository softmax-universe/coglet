import AppKit
import CoreText
import PDFKit
import SoftmaxCore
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
        session.release(); session.release()
        XCTAssertNil(session.document); XCTAssertNil(session.view.document)
        XCTAssertNil(session.snapshot()); XCTAssertNil(session.apply(.init(page: 1)))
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
                    session.release(); window.contentView = nil; window.close()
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

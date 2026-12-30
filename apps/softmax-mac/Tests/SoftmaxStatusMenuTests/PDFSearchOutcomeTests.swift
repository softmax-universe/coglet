import AppKit
import CoreText
import PDFKit
@testable import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class PDFSearchOutcomeTests: XCTestCase {
    private func fixture() throws -> URL {
        let data = NSMutableData()
        let consumer = try XCTUnwrap(CGDataConsumer(data: data))
        var box = CGRect(x: 0, y: 0, width: 400, height: 500)
        let context = try XCTUnwrap(CGContext(consumer: consumer, mediaBox: &box, nil))
        context.beginPDFPage(nil)
        let text = NSAttributedString(string: "Hello PDF", attributes: [.font: NSFont.systemFont(ofSize: 18)])
        context.textPosition = CGPoint(x: 30, y: 400)
        CTLineDraw(CTLineCreateWithAttributedString(text), context)
        context.endPDFPage(); context.closePDF()
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".pdf")
        try (data as Data).write(to: url)
        addTeardownBlock { try FileManager.default.removeItem(at: url) }
        return url
    }

    func testInitialPendingZeroPositiveAndClearedOutcomes() async throws {
        let url = try fixture()
        let gate = DispatchSemaphore(value: 0)
        let entered = expectation(description: "extraction held")
        let once = PDFSearchWorker.Cancellation()
        let worker = PDFSearchWorker {
            if !once.isCancelled {
                once.cancel(); entered.fulfill(); _ = gate.wait(timeout: .now() + 5)
            }
        }
        defer { gate.signal() }
        let session = try await PDFSurfaceSession.prepare(url: url, policy: .init(allowedFolders: [url]), worker: worker)
        defer { session.dispose() }
        XCTAssertNil(session.error)
        XCTAssertEqual(session.searchOutcome, .idle)
        XCTAssertNil(session.searchOutcome.status)
        _ = session.apply(.init(search: "absent"))
        await fulfillment(of: [entered], timeout: 2)
        XCTAssertEqual(session.searchOutcome, .pending)
        XCTAssertTrue(session.searching)
        gate.signal()
        let zero = await session.finishSearch()
        XCTAssertEqual(zero?.matches, 0)
        XCTAssertEqual(session.searchOutcome, .completed(matches: 0, truncated: false))
        XCTAssertEqual(session.searchOutcome.status, "No matches")
        XCTAssertFalse(session.searching)
        // Navigation and rejected updates must not erase a completed outcome.
        _ = session.apply(.init(page: 1))
        XCTAssertNil(session.apply(.init(page: 2)))
        XCTAssertNil(session.apply(.init(search: String(repeating: "x", count: 10000))))
        XCTAssertEqual(session.searchOutcome.status, "No matches")
        _ = session.apply(.init(search: ""))
        XCTAssertEqual(session.searchOutcome, .idle)
        XCTAssertNil(session.searchOutcome.status)
        _ = session.apply(.init(search: "Hello"))
        XCTAssertEqual(session.searchOutcome, .pending)
        XCTAssertEqual(session.searchOutcome.status, "Searching…")
        let positive = await session.finishSearch()
        XCTAssertEqual(positive?.matches, 1)
        XCTAssertEqual(session.searchOutcome, .completed(matches: 1, truncated: false))
        _ = session.apply(.init(search: ""))
        XCTAssertEqual(session.searchOutcome, .idle)
        XCTAssertNil(session.searchOutcome.status)
        XCTAssertEqual(session.matches, 0)
        XCTAssertFalse(session.truncated)
        XCTAssertEqual(PDFSurfaceSession.SearchOutcome.completed(matches: 0, truncated: true).status,
                       "0 matches (search limit reached)")
    }

    func testSupersededAndClearedExtractionCannotInstallOldOutcome() async throws {
        let url = try fixture()
        let entered = expectation(description: "old extraction held")
        let gate = DispatchSemaphore(value: 0)
        let once = PDFSearchWorker.Cancellation()
        let worker = PDFSearchWorker {
            if !once.isCancelled {
                once.cancel(); entered.fulfill(); _ = gate.wait(timeout: .now() + 5)
            }
        }
        defer { gate.signal() }
        let session = try await PDFSurfaceSession.prepare(url: url, policy: .init(allowedFolders: [url]), worker: worker)
        defer { session.dispose() }
        _ = session.apply(.init(search: "Hello"))
        await fulfillment(of: [entered], timeout: 2)
        _ = session.apply(.init(search: "absent"))
        XCTAssertEqual(session.searchOutcome, .pending)
        gate.signal()
        _ = await session.finishSearch()
        XCTAssertEqual(session.searchOutcome, .completed(matches: 0, truncated: false))
        // Queue another completion, then clear synchronously before its MainActor install.
        _ = session.apply(.init(search: "Hello"))
        _ = session.apply(.init(search: ""))
        let drained = expectation(description: "worker drained")
        worker.submit(.init(data: Data(), query: "x", cancellation: .init()) { _ in drained.fulfill() })
        await fulfillment(of: [drained], timeout: 2)
        await Task.yield()
        XCTAssertEqual(session.searchOutcome, .idle)
        XCTAssertEqual(session.matches, 0)
        XCTAssertNil(session.view.highlightedSelections?.first)
        session.dispose()
        XCTAssertEqual(session.searchOutcome, .idle)
    }

    func testCompletedStatusReadableAtMinimumSizeInEverySettingsTextSizeAndAppearance() async throws {
        let url = try fixture()
        for scale in [1.0, 1.3, 1.6] {
            for dark in [false, true] {
                for query in ["absent", "Hello"] {
                    let session = try await PDFSurfaceSession.prepare(url: url, policy: .init(allowedFolders: [url]))
                    defer { session.dispose() }
                    _ = session.apply(.init(search: query, sidebar: .thumbnails))
                    _ = await session.finishSearch()
                    let expected = query == "absent" ? "No matches" : "1 matches"
                    let host = NSHostingView(rootView: PDFSurfaceView(session: session).modifier(SoftmaxTheme())
                        .environment(\.softmaxTextScale, scale).environment(\.colorScheme, dark ? .dark : .light))
                    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 480),
                                          styleMask: [.borderless], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.contentView = host; window.orderBack(nil)
                    defer { window.contentView = nil; window.close() }
                    host.sizingOptions = []
                    host.frame = NSRect(x: 0, y: 0, width: 320, height: 480)
                    window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                    host.layoutSubtreeIfNeeded()
                    try await Task.sleep(for: .milliseconds(50))
                    host.layoutSubtreeIfNeeded()
                    let label = try XCTUnwrap(descendants(host).first {
                        $0.accessibilityIdentifier() == "pdf-search-outcome"
                    })
                    XCTAssertEqual(label.accessibilityLabel(), expected)
                    let rect = label.convert(label.bounds, to: host)
                    XCTAssertTrue(host.bounds.contains(rect))
                    XCTAssertGreaterThanOrEqual(rect.height, ceil(NSFont.systemFont(ofSize: 13 * scale).ascender
                        - NSFont.systemFont(ofSize: 13 * scale).descender))
                    let pdf = session.view.convert(session.view.bounds, to: host)
                    XCTAssertGreaterThan(pdf.height, 40)
                    XCTAssertGreaterThan(pdf.width, 100)
                    for control in descendants(host) where (control is NSButton || control is NSTextField)
                        && !control.isHidden && !control.isDescendant(of: session.view)
                        && control !== label && !control.isDescendant(of: label) {
                        let frame = control.convert(control.bounds, to: host)
                        XCTAssertTrue(host.bounds.insetBy(dx: -1, dy: -1).contains(frame))
                        XCTAssertFalse(frame.intersects(rect), "Status must not squeeze/overlap controls")
                        if let field = control as? NSTextField, !field.isEditable {
                            XCTAssertGreaterThanOrEqual(field.bounds.width + 1, field.cell?.cellSize.width ?? 0)
                        }
                    }
                    try assertContrast(host, rect: rect, dark: dark)
                }
            }
        }
    }

    private func assertContrast(_ host: NSView, rect: NSRect, dark: Bool) throws {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 320, pixelsHigh: 480,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = host.bounds.size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        func luminance(_ x: Int, _ y: Int) throws -> Double {
            let c = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
            func linear(_ v: CGFloat) -> Double {
                v <= 0.04045 ? Double(v) / 12.92 : pow((Double(v) + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * linear(c.redComponent) + 0.7152 * linear(c.greenComponent) + 0.0722 * linear(c.blueComponent)
        }
        let top = host.isFlipped ? rect.minY : host.bounds.height - rect.maxY
        let background = try luminance(Int(rect.maxX) - 1, Int(top))
        XCTAssertEqual(background < 0.5, dark)
        var best = 1.0
        for y in Int(top)..<Int(top + rect.height) {
            for x in Int(rect.minX)..<Int(rect.maxX) {
                let ink = try luminance(x, y)
                best = max(best, (max(ink, background) + 0.05) / (min(ink, background) + 0.05))
            }
        }
        XCTAssertGreaterThanOrEqual(best, 4.5, "Completed search status at 1x")
    }
    private func descendants(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(descendants) }
}

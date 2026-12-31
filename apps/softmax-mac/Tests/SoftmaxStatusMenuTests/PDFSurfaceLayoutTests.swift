import AppKit
import CoreText
import PDFKit
@testable import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class PDFSurfaceLayoutTests: XCTestCase {
    private func fixture(text content: String = "Hello PDF world", fontSize: CGFloat = 18,
                         pageSize: CGSize = CGSize(width: 400, height: 500)) throws -> URL {
        let data = NSMutableData()
        let consumer = try XCTUnwrap(CGDataConsumer(data: data))
        var box = CGRect(origin: .zero, size: pageSize)
        let context = try XCTUnwrap(CGContext(consumer: consumer, mediaBox: &box, nil))
        for _ in 0..<2 {
            context.beginPDFPage(nil)
            let text = NSAttributedString(string: content, attributes: [.font: NSFont.systemFont(ofSize: fontSize)])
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
    func testSearchCalloutsPageSelectionAndRelease() async throws {
        let url = try fixture(), session = try await PDFSurfaceSession.prepare(url: url, policy: .init(allowedFolders: [url]))
        XCTAssertNil(session.error)
        _ = session.apply(.init(search: "hello", callout: "Look here"))
        let found = await session.finishSearch()
        XCTAssertEqual(found?.matches, 2)
        XCTAssertEqual(callouts(session.document?.page(at: 0))?.count, 1)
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
    func testEncryptedInitiallyUnlockedPDFIsRejected() async throws {
        let url = try encryptedFixture(userPassword: "")
        let document = try XCTUnwrap(PDFDocument(url: url))
        XCTAssertTrue(document.isEncrypted)
        XCTAssertFalse(document.isLocked, "Empty user password fixture must open unlocked")
        do {
            _ = try await PDFSurfaceSession.prepare(url: url, policy: .init(allowedFolders: [url]))
            XCTFail("Encrypted PDF admitted")
        } catch { XCTAssertEqual(error as? DisplaySurfaceError, .invalidPDF) }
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
        let first = try await manager.openAsync(.pdf(valid))
        let original = try XCTUnwrap(manager.windows[first] as? AppKitDisplaySurfaceWindow)
        let session = try XCTUnwrap(original.pdfSession)
        let document = try XCTUnwrap(session.document)
        _ = session.apply(.init(page: 2, search: "Hello", callout: "Keep"))
        _ = await session.finishSearch()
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
            XCTAssertEqual(callouts(document.page(at: 0))?.count, 1)
        }
    }
    func testMinimumGeometryAtTextSizesAndAppearances() async throws {
        let url = try fixture()
        for scale in [1.0, 1.6] {
            for dark in [false, true] {
                for sidebar in [DisplayPDFUpdate.Sidebar.none, .outline, .thumbnails] {
                    let gate = DispatchSemaphore(value: 0)
                    let worker = PDFSearchWorker { _ = gate.wait(timeout: .now() + 2) }
                    defer { gate.signal(); gate.signal() }
                    let session = try await PDFSurfaceSession.prepare(url: url, policy: .init(allowedFolders: [url]), worker: worker)
                    _ = session.apply(.init(search: "Hello"))
                    XCTAssertTrue(session.searching)
                    _ = session.apply(.init(sidebar: sidebar))
                    let host = NSHostingView(rootView: PDFSurfaceView(session: session).modifier(SoftmaxTheme())
                        .environment(\.softmaxTextScale, scale).environment(\.colorScheme, dark ? .dark : .light))
                    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 480),
                                          styleMask: [.borderless], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.contentView = host; window.orderBack(nil)
                    host.frame = NSRect(x: 0, y: 0, width: 320, height: 480)
                    host.sizingOptions = []
                    window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                    host.layoutSubtreeIfNeeded()
                    try await Task.sleep(for: .milliseconds(50))
                    let frame = session.view.convert(session.view.bounds, to: host)
                    XCTAssertGreaterThan(frame.height, 40); XCTAssertGreaterThan(frame.width, 100)
                    XCTAssertTrue(host.bounds.insetBy(dx: -1, dy: -1).contains(frame), "PDF clipped: \(frame)")
                    for control in descendants(host).filter({ $0 is NSButton || $0 is NSTextField }) where !control.isHidden {
                        let rect = control.convert(control.bounds, to: host)
                        // Ignore PDFKit's internal scrolled page widgets.
                        if control.isDescendant(of: session.view) { continue }
                        XCTAssertTrue(host.bounds.insetBy(dx: -1, dy: -1).contains(rect), "Chrome clipped: \(rect)")
                    }
                    try assertSearchingContrast(host, dark: dark)
                    session.dispose(); window.contentView = nil; window.close()
                }
            }
        }
    }
    func testHeldExtractionAllowsNavigationReplacementAndClose() async throws {
        let url = try fixture()
        let entered = expectation(description: "worker extracting")
        let gate = DispatchSemaphore(value: 0)
        let worker = PDFSearchWorker {
            entered.fulfill()
            _ = gate.wait(timeout: .now() + 5)
        }
        let session = try await PDFSurfaceSession.prepare(url: url, policy: .init(allowedFolders: [url]), worker: worker)
        _ = session.apply(.init(search: "Hello", callout: "Stale"))
        await fulfillment(of: [entered], timeout: 2)
        XCTAssertTrue(session.searching)
        XCTAssertEqual(session.apply(.init(page: 2))?.page, 2, "Main actor is not blocked by extraction")
        let old = Task { @MainActor in await session.finishSearch() }
        await Task.yield()
        _ = session.apply(.init(search: "world", callout: "Replacement"))
        let retired = await old.value
        XCTAssertNil(retired)
        _ = session.apply(.init(search: ""))
        XCTAssertFalse(session.searching)
        _ = session.apply(.init(search: "Hello", callout: "Closed"))
        XCTAssertTrue(session.searching)
        let closing = Task { @MainActor in await session.finishSearch() }
        await Task.yield()
        session.dispose()
        let closed = await closing.value
        XCTAssertNil(closed)
        gate.signal()
        // Drain past the cancelled requests before asserting no late document mutation.
        let drained = expectation(description: "worker drained")
        worker.submit(.init(data: Data(), query: "x", cancellation: .init()) { _ in drained.fulfill() })
        await fulfillment(of: [drained], timeout: 2)
        XCTAssertNil(session.document); XCTAssertNil(session.view.document)
        XCTAssertEqual(session.matches, 0)
    }

    func testReplacementUsesPrivateSnapshotAndOnlyLatestCallouts() async throws {
        let url = try fixture()
        let entered = expectation(description: "first extraction held")
        let gate = DispatchSemaphore(value: 0)
        // Only hold the first page extraction; subsequent pages/requests proceed.
        let once = PDFSearchWorker.Cancellation()
        let worker = PDFSearchWorker {
            if !once.isCancelled {
                once.cancel(); entered.fulfill(); _ = gate.wait(timeout: .now() + 5)
            }
        }
        let session = try await PDFSurfaceSession.prepare(url: url, policy: .init(allowedFolders: [url]), worker: worker)
        _ = session.apply(.init(search: "Hello", callout: "Old"))
        await fulfillment(of: [entered], timeout: 2)
        try Data("changed on disk".utf8).write(to: url)
        _ = session.apply(.init(search: "world", callout: "New"))
        gate.signal()
        let result = await session.finishSearch()
        XCTAssertEqual(result?.matches, 2); XCTAssertEqual(result?.truncated, false)
        for index in 0..<2 {
            XCTAssertEqual(callouts(session.document?.page(at: index))?.map(\.contents), ["New"])
        }
        session.dispose()
    }

    func testMatchLimitAndEmptySearchRetainReporting() async throws {
        let url = try fixture(text: String(repeating: "x ", count: 250), fontSize: 1)
        let session = try await PDFSurfaceSession.prepare(url: url, policy: .init(allowedFolders: [url]))
        _ = session.apply(.init(search: "x", callout: "Bounded"))
        let state = await session.finishSearch()
        XCTAssertEqual(state?.matches, 200); XCTAssertEqual(state?.truncated, true)
        XCTAssertEqual(callouts(session.document?.page(at: 0))?.count, 200)
        let cleared = session.apply(.init(search: ""))
        XCTAssertEqual(cleared?.matches, 0); XCTAssertEqual(cleared?.truncated, false)
        XCTAssertEqual(session.document?.page(at: 0)?.annotations.count, 0)
        session.dispose()
    }

    func testHeldPreparationKeepsMainActorResponsiveAndRetiresLateOpen() async throws {
        let url = try fixture()
        for retirement in 0..<4 {
            let entered = expectation(description: "preparation held")
            let gate = DispatchSemaphore(value: 0)
            let host = AppKitDisplaySurfaceHost()
            host.pdfPreparation = PDFPreparationWorker {
                entered.fulfill()
                _ = gate.wait(timeout: .now() + 5)
            }
            let manager = DisplaySurfaceManager(host: host, policy: .init(allowedFolders: [url]))
            host.policyProvider = { manager.policy }
            let survivor = try manager.open(.text("Keep"))
            let opening = Task { @MainActor in
                try await manager.openAsync(.pdf(url), replacing: retirement == 3 ? survivor : nil)
            }
            await fulfillment(of: [entered], timeout: 2)
            let heartbeat = Task { @MainActor in manager.list().count }
            let count = await heartbeat.value
            XCTAssertEqual(count, 1, "Held PDF preparation must not block the main actor")
            switch retirement {
            case 0: opening.cancel()
            case 1: manager.closeAll()
            case 3: manager.close(survivor)
            default: manager.setEnabled(false); manager.setEnabled(true)
            }
            gate.signal()
            do { _ = try await opening.value; XCTFail("Retired preparation published") }
            catch { XCTAssertTrue(error is CancellationError) }
            XCTAssertEqual(manager.list().map(\.id), retirement == 0 ? [survivor] : [])
            manager.closeAll()
        }
    }

    func testPreparationRejectsPageLimitWithoutEviction() async throws {
        let url = try fixture()
        let document = PDFDocument()
        let source = try XCTUnwrap(PDFDocument(url: url)?.page(at: 0))
        for index in 0..<2001 { document.insert(try XCTUnwrap(source.copy() as? PDFPage), at: index) }
        try XCTUnwrap(document.dataRepresentation()).write(to: url)
        let host = AppKitDisplaySurfaceHost()
        let manager = DisplaySurfaceManager(host: host, policy: .init(allowedFolders: [url]))
        for _ in 0..<DisplaySurfaceManager.maxSurfaces { try manager.open(.text("Keep")) }
        defer { manager.closeAll() }
        let before = manager.list()
        do { _ = try await manager.openAsync(.pdf(url)); XCTFail("Over-limit PDF admitted") }
        catch { XCTAssertEqual(error as? DisplaySurfaceError, .invalidPDF) }
        XCTAssertEqual(manager.list(), before)
    }

    func testPreparedSnapshotStripsActionsAndSurvivesSourceReplacement() async throws {
        let url = try fixture()
        let source = try XCTUnwrap(PDFDocument(url: url))
        let page = try XCTUnwrap(source.page(at: 0))
        for type in [PDFAnnotationSubtype.link, .widget] {
            page.addAnnotation(PDFAnnotation(bounds: CGRect(x: 10, y: 10, width: 20, height: 20),
                forType: type, withProperties: nil))
        }
        try XCTUnwrap(source.dataRepresentation()).write(to: url)
        let snapshot = try await PDFPreparationWorker().prepare(url: url, policy: .init(allowedFolders: [url]))
        try Data("not a PDF anymore".utf8).write(to: url)
        let session = PDFSurfaceSession(snapshot: snapshot)
        XCTAssertEqual(session.document?.pageCount, 2)
        XCTAssertTrue(session.document?.page(at: 0)?.annotations.isEmpty == true)
        XCTAssertNil(snapshot.takeDocument(), "Native handoff is single-use")
        session.dispose()
    }

    private func assertSearchingContrast(_ host: NSView, dark: Bool, identifier: String = "pdf-searching") throws {
        // Render precisely 1 pixel per point. Sample only the searching label's region.
        let label = try XCTUnwrap(descendants(host).first { $0.accessibilityIdentifier() == identifier })
        let rect = label.convert(label.bounds, to: host)
        XCTAssertTrue(host.bounds.contains(rect)); XCTAssertGreaterThan(rect.height, 8)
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
        let area = rect.intersection(host.bounds)
        let top = host.isFlipped ? area.minY : host.bounds.height - area.maxY
        let background = try luminance(Int(area.maxX) - 1, Int(top))
        XCTAssertEqual(background < 0.5, dark)
        var best = 1.0
        for y in Int(top)..<Int(top + area.height) {
            for x in Int(area.minX)..<Int(area.maxX) {
                let ink = try luminance(x, y)
                best = max(best, (max(ink, background) + 0.05) / (min(ink, background) + 0.05))
            }
        }
        XCTAssertGreaterThanOrEqual(best, 4.5, "Searching text at 1x")
    }

    func testThumbnailPlaceholderAndImageGeometryAndContrast() async throws {
        try await assertThumbnailGeometry(pageSize: CGSize(width: 400, height: 500))
    }
    func testLandscapeThumbnailPlaceholderAndImageGeometryAndContrast() async throws {
        try await assertThumbnailGeometry(pageSize: CGSize(width: 800, height: 400))
    }
    private func assertThumbnailGeometry(pageSize: CGSize) async throws {
        let url = try fixture(pageSize: pageSize)
        for scale in [1.0, 1.3, 1.6] {
            for dark in [false, true] {
                let entered = expectation(description: "thumbnail held")
                let gate = DispatchSemaphore(value: 0)
                let once = PDFSearchWorker.Cancellation()
                let worker = PDFThumbnailWorker(beforeRender: {
                    if !once.isCancelled {
                        once.cancel(); entered.fulfill(); _ = gate.wait(timeout: .now() + 10)
                    }
                })
                defer { gate.signal() }
                let snapshot = try await PDFPreparationWorker().prepare(url: url, policy: .init(allowedFolders: [url]))
                let session = PDFSurfaceSession(snapshot: snapshot, thumbnailWorker: worker)
                defer { session.dispose() }
                _ = session.apply(.init(sidebar: .thumbnails))
                let host = NSHostingView(rootView: PDFSurfaceView(session: session).modifier(SoftmaxTheme())
                    .environment(\.softmaxTextScale, scale).environment(\.colorScheme, dark ? .dark : .light))
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 480),
                    styleMask: [.borderless], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.contentView = host; window.orderBack(nil)
                defer { window.contentView = nil; window.close() }
                host.sizingOptions = []; host.frame = NSRect(x: 0, y: 0, width: 320, height: 480)
                window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                host.layoutSubtreeIfNeeded()
                await fulfillment(of: [entered], timeout: 2)
                XCTAssertNil(session.thumbnails.images[1], "Placeholder while rasterization is held")
                var before: NSRect?
                for completed in [false, true] {
                    if completed {
                        gate.signal()
                        for _ in 0..<200 where session.thumbnails.images[1] == nil {
                            try await Task.sleep(for: .milliseconds(10))
                        }
                        XCTAssertNotNil(session.thumbnails.images[1])
                    }
                    host.layoutSubtreeIfNeeded()
                    try await Task.sleep(for: .milliseconds(50))
                    host.layoutSubtreeIfNeeded()
                    let label = try XCTUnwrap(descendants(host).first {
                        $0.accessibilityIdentifier() == "pdf-thumbnail-label-1"
                    })
                    let rect = label.convert(label.bounds, to: host)
                    XCTAssertTrue(host.bounds.contains(rect))
                    XCTAssertGreaterThan(rect.width, 40)
                    if let before { XCTAssertEqual(rect, before, "No layout shift on completion") }
                    else { before = rect }
                    let pdf = session.view.convert(session.view.bounds, to: host)
                    XCTAssertGreaterThan(pdf.height, 40); XCTAssertGreaterThan(pdf.width, 100)
                    XCTAssertFalse(pdf.intersects(rect))
                    try assertSearchingContrast(host, dark: dark, identifier: "pdf-thumbnail-label-1")
                    let imageID = "pdf-thumbnail-\(completed ? "image" : "placeholder")-1"
                    let imageView = try XCTUnwrap(descendants(host).first {
                        $0.accessibilityIdentifier() == imageID
                    } as? NSImageView)
                    // AppKit's alignment rect must equal its frame, for both
                    // the SF Symbol placeholder and the completed PDF raster.
                    XCTAssertEqual(imageView.alignmentRectInsets.top, 0)
                    XCTAssertEqual(imageView.alignmentRectInsets.bottom, 0)
                    XCTAssertEqual(imageView.alignmentRectInsets.left, 0)
                    XCTAssertEqual(imageView.alignmentRectInsets.right, 0)
                    XCTAssertEqual(imageView.intrinsicContentSize, NSSize(width: 48, height: 60))
                    let imageRect = imageView.convert(imageView.bounds, to: host)
                    XCTAssertEqual(imageRect.size, NSSize(width: 48, height: 60))
                    XCTAssertTrue(host.bounds.contains(imageRect))
                    XCTAssertFalse(imageRect.intersects(rect))
                    let image = try XCTUnwrap(imageView.image)
                    XCTAssertEqual(imageView.imageScaling, .scaleProportionallyUpOrDown)
                    if completed {
                        XCTAssertEqual(image.size.width / image.size.height,
                                       pageSize.width / pageSize.height, accuracy: 0.05)
                    }
                    if !completed { try assertSearchingContrast(host, dark: dark, identifier: imageID) }
                }
            }
        }
    }

    func testWindowCloseReleasesDocument() async throws {
        let url = try fixture()
        let prepared = try await PDFSurfaceSession.prepare(url: url, policy: .init(allowedFolders: [url]))
        let window = AppKitDisplaySurfaceWindow(id: UUID(), content: .pdf(url), title: "PDF",
            policy: .init(allowedFolders: [url]), after: nil, preparedPDF: prepared, onClosed: { _ in })
        let session = try XCTUnwrap(window.pdfSession)
        XCTAssertNotNil(session.document)
        window.close()
        XCTAssertNil(session.document); XCTAssertNil(session.view.document)
    }
    /// PDFKit may expose a text note's popup as a second annotation. Count
    /// notes, and verify every extra annotation is exactly an owned popup.
    /// Clear/disposal assertions above still require zero total annotations.
    private func callouts(_ page: PDFPage?) -> [PDFAnnotation]? {
        guard let all = page?.annotations else { return nil }
        let notes = all.filter { $0.type != "Popup" }
        let popups = all.filter { $0.type == "Popup" }
        XCTAssertTrue(notes.allSatisfy { $0.type == "Text" })
        XCTAssertEqual(Set(popups.map(ObjectIdentifier.init)),
                       Set(notes.compactMap(\.popup).map(ObjectIdentifier.init)))
        return notes
    }
    private func descendants(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(descendants) }
}

import AppKit
import PDFKit
@testable import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor final class PDFThumbnailResponsivenessTests: XCTestCase {
    private func fixture(pages: Int = 2, pageSize: CGSize = CGSize(width: 400, height: 500)) throws -> URL {
        let data = NSMutableData()
        let consumer = try XCTUnwrap(CGDataConsumer(data: data))
        var box = CGRect(origin: .zero, size: pageSize)
        let context = try XCTUnwrap(CGContext(consumer: consumer, mediaBox: &box, nil))
        for _ in 0..<pages {
            context.beginPDFPage(nil)
            context.setFillColor(NSColor.black.cgColor)
            context.fill(CGRect(x: 20, y: 20, width: 100, height: 100))
            context.endPDFPage()
        }
        context.closePDF()
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".pdf")
        try (data as Data).write(to: url)
        addTeardownBlock { try FileManager.default.removeItem(at: url) }
        return url
    }
    private func waitForImage(_ thumbnails: PDFThumbnails, page: Int) async throws -> NSImage {
        for _ in 0..<200 where thumbnails.images[page] == nil {
            try await Task.sleep(for: .milliseconds(10))
        }
        return try XCTUnwrap(thumbnails.images[page])
    }
    func testHeldRenderAllowsNavigationSelectionAndCloseWithoutLateInstall() async throws {
        let url = try fixture()
        let entered = expectation(description: "raster ready but completion held")
        let exited = expectation(description: "worker released")
        let gate = DispatchSemaphore(value: 0)
        let worker = PDFThumbnailWorker(afterRender: {
            XCTAssertFalse(Thread.isMainThread)
            entered.fulfill()
            _ = gate.wait(timeout: .now() + 10)
            exited.fulfill()
        })
        defer { gate.signal() }
        let snapshot = try await PDFPreparationWorker().prepare(url: url, policy: .init(allowedFolders: [url]))
        let session = PDFSurfaceSession(snapshot: snapshot, thumbnailWorker: worker)
        session.thumbnails.show(1)
        await fulfillment(of: [entered], timeout: 2)
        XCTAssertNil(session.thumbnails.images[1])
        XCTAssertEqual(session.apply(.init(page: 2, sidebar: .thumbnails))?.page, 2)
        session.view.clearSelection()
        XCTAssertEqual(session.snapshot()?.selection, "")
        session.dispose()
        XCTAssertNil(session.snapshot())
        gate.signal()
        await fulfillment(of: [exited], timeout: 2)
        // Let the already-produced raster's continuation attempt its main-actor install.
        try await Task.sleep(for: .milliseconds(100))
        session.thumbnails.show(1)
        XCTAssertTrue(session.thumbnails.images.isEmpty)
        XCTAssertNil(session.document); XCTAssertNil(session.view.document)
    }
    func testLandscapeThumbnailPreservesRasterAspectRatio() async throws {
        let url = try fixture(pages: 1, pageSize: CGSize(width: 800, height: 400))
        let snapshot = try await PDFPreparationWorker().prepare(url: url, policy: .init(allowedFolders: [url]))
        let session = PDFSurfaceSession(snapshot: snapshot)
        defer { session.dispose() }
        session.thumbnails.show(1)
        let image = try await waitForImage(session.thumbnails, page: 1)
        let raster = try XCTUnwrap(image.cgImage(forProposedRect: nil, context: nil, hints: nil))
        XCTAssertEqual(CGFloat(raster.width) / CGFloat(raster.height), 2, accuracy: 0.05)
        XCTAssertEqual(image.size.width / image.size.height,
                       CGFloat(raster.width) / CGFloat(raster.height), accuracy: 0.001)
        XCTAssertLessThanOrEqual(image.size.width, 48)
        XCTAssertLessThanOrEqual(image.size.height, 60)
    }
    func testSnapshotReuseAndBoundedCache() async throws {
        let url = try fixture(pages: PDFThumbnails.capacity + 1)
        let snapshot = try await PDFPreparationWorker().prepare(url: url, policy: .init(allowedFolders: [url]))
        let session = PDFSurfaceSession(snapshot: snapshot)
        defer { session.dispose() }
        // Rendering must use the admitted bytes, not reopen this now-invalid source.
        try Data("replaced".utf8).write(to: url)
        session.thumbnails.show(1)
        let first = try await waitForImage(session.thumbnails, page: 1)
        session.thumbnails.hide(1)
        for _ in 0..<5 {
            _ = session.apply(.init(page: 2, search: "", sidebar: .thumbnails))
            session.thumbnails.show(1); session.thumbnails.hide(1)
        }
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertTrue(first === session.thumbnails.images[1], "Unrelated updates reuse the finished image")
        for page in 2...(PDFThumbnails.capacity + 1) {
            session.thumbnails.show(page)
            _ = try await waitForImage(session.thumbnails, page: page)
            session.thumbnails.hide(page)
            XCTAssertLessThanOrEqual(session.thumbnails.images.count, PDFThumbnails.capacity)
        }
        XCTAssertNil(session.thumbnails.images[1], "Least recently used image evicted")
        session.thumbnails.show(1)
        _ = try await waitForImage(session.thumbnails, page: 1)
        XCTAssertEqual(session.thumbnails.images.count, PDFThumbnails.capacity)
    }
}

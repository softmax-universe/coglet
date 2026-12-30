import AVKit
import Darwin
import SoftmaxCore
import SwiftUI
import WebKit
import XCTest
@testable import Softmax

/// App-side display-surface pieces: movie player release seam and the web surface's strict policy.
@MainActor
final class DisplaySurfaceViewsTests: XCTestCase {
    private let policy = DisplayURLPolicy(allowedFolders: [])

    func testMoviePlayerSessionReleasesPlayerOnce() {
        let session = MoviePlayerSession(url: URL(string: "https://example.com/a.mp4")!)
        XCTAssertNotNil(session.player)
        session.stopAndRelease()
        XCTAssertNil(session.player)
        XCTAssertTrue(session.released)
        session.stopAndRelease() // idempotent
        XCTAssertNil(session.player)
    }

    func testMovieSurfaceInstantiatesPlayerView() throws {
        let session = MoviePlayerSession(url: URL(fileURLWithPath: "/tmp/softmax-missing.mp4"))
        defer { session.stopAndRelease() }
        let host = NSHostingView(rootView: MovieSurfaceView(session: session))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))

        func playerView(in view: NSView) -> AVPlayerView? {
            (view as? AVPlayerView) ?? view.subviews.lazy.compactMap { playerView(in: $0) }.first
        }
        XCTAssertTrue(try XCTUnwrap(playerView(in: host)).player === session.player)
    }

    func testWebNavigationPolicy() {
        XCTAssertEqual(WebSurfaceCoordinator.navigationPolicy(for: URL(string: "https://example.com/"), policy: policy), .allow)
        XCTAssertEqual(WebSurfaceCoordinator.navigationPolicy(for: URL(string: "http://localhost:8080/"), policy: policy), .allow)
        for raw in ["http://example.com/", "javascript:alert(1)", "data:text/html,x", "softmax-console://app/",
                    "file:///etc/passwd", "about:blank", "https://u:p@example.com/"] {
            XCTAssertEqual(WebSurfaceCoordinator.navigationPolicy(for: URL(string: raw), policy: policy), .cancel, raw)
        }
        XCTAssertEqual(WebSurfaceCoordinator.navigationPolicy(for: nil, policy: policy), .cancel)
    }

    func testWebConfigurationIsNonPersistent() {
        let config = WebSurfaceCoordinator.makeConfiguration()
        XCTAssertFalse(config.websiteDataStore.isPersistent)
    }

    func testPopupLoadsInSameSurfaceOrIsRefused() {
        let page = URL(string: "https://example.com/")
        let allowed = URL(string: "https://example.org/next")
        XCTAssertEqual(WebSurfaceCoordinator.popupTarget(for: allowed, policy: policy, from: page), allowed)
        XCTAssertNil(WebSurfaceCoordinator.popupTarget(for: URL(string: "http://example.org/"), policy: policy, from: page))
        XCTAssertNil(WebSurfaceCoordinator.popupTarget(for: URL(string: "javascript:alert(1)"), policy: policy, from: page))
        XCTAssertNil(WebSurfaceCoordinator.popupTarget(for: nil, policy: policy, from: page))
    }

    func testRemotePageCannotNavigateToFileURL() throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appendingPathComponent("a.html")
        let filePolicy = DisplayURLPolicy(allowedFolders: [folder])
        XCTAssertEqual(WebSurfaceCoordinator.navigationPolicy(for: file, policy: filePolicy, from: nil), .allow)
        XCTAssertEqual(WebSurfaceCoordinator.navigationPolicy(for: file, policy: filePolicy, from: file), .allow)
        XCTAssertEqual(WebSurfaceCoordinator.navigationPolicy(for: file, policy: filePolicy, from: URL(string: "https://example.com/")), .cancel)
    }

    func testRedirectsAreRevalidated() {
        func request(_ raw: String) -> URLRequest { URLRequest(url: URL(string: raw)!) }
        XCTAssertNotNil(PolicyRedirectGuard.redirectTarget(request("https://cdn.example.com/a.png"), policy: policy))
        XCTAssertNil(PolicyRedirectGuard.redirectTarget(request("http://192.168.1.2/a.png"), policy: policy))
        XCTAssertNil(PolicyRedirectGuard.redirectTarget(request("https://u:p@example.com/a.png"), policy: policy))
        XCTAssertNil(PolicyRedirectGuard.redirectTarget(request("file:///etc/passwd"), policy: policy))
    }

    func testReadAccessScopeIsNarrowOutsideSurfacesFolder() {
        let surfaces = URL(fileURLWithPath: "/tmp/softmax-test-surfaces", isDirectory: true)
        let inside = surfaces.appendingPathComponent("site/index.html")
        let outside = URL(fileURLWithPath: "/tmp/other/page.html")
        XCTAssertEqual(WebSurfaceView.readAccessScope(for: inside, surfacesFolder: surfaces).lastPathComponent, "site")
        XCTAssertEqual(WebSurfaceView.readAccessScope(for: outside, surfacesFolder: surfaces), outside)
    }

    /// A sparse file of `size` zero bytes.
    private func imageFile(size: Int) throws -> URL {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".png")
        try Data().write(to: file)
        addTeardownBlock { try? FileManager.default.removeItem(at: file) }
        try resize(file, to: size)
        return file
    }

    private func resize(_ file: URL, to size: Int) throws {
        let handle = try FileHandle(forWritingTo: file)
        defer { try? handle.close() }
        try handle.truncate(atOffset: UInt64(size))
    }

    private func assertTooLarge(_ expression: @autoclosure () throws -> Data, line: UInt = #line) {
        XCTAssertThrowsError(try expression(), line: line) {
            XCTAssertEqual(($0 as? URLError)?.code, .dataLengthExceedsMaximum, line: line)
        }
    }

    func testImageLoaderAcceptsALocalFileAtTheLimit() throws {
        let file = try imageFile(size: ImageSurfaceLoader.maxBytes)
        XCTAssertEqual(try ImageSurfaceLoader.readFile(file).count, ImageSurfaceLoader.maxBytes)
    }

    func testImageLoaderRejectsOversizedLocalFile() throws {
        let file = try imageFile(size: ImageSurfaceLoader.maxBytes + 1)
        assertTooLarge(try ImageSurfaceLoader.readFile(file, didInspect: { XCTFail("refused before reading") }))
    }

    func testImageLoaderBoundsAFileThatGrowsAfterInspection() throws {
        let file = try imageFile(size: 16)
        assertTooLarge(try ImageSurfaceLoader.readFile(file, didInspect: {
            try self.resize(file, to: ImageSurfaceLoader.maxBytes + 1)
        }))
    }

    func testImageLoaderReadsTheOpenedFileWhenThePathIsReplaced() throws {
        let file = try imageFile(size: 16)
        let larger = try imageFile(size: ImageSurfaceLoader.maxBytes + 1)
        let data = try ImageSurfaceLoader.readFile(file, didInspect: {
            _ = try FileManager.default.replaceItemAt(file, withItemAt: larger)
        })
        XCTAssertEqual(data.count, 16)
        assertTooLarge(try ImageSurfaceLoader.readFile(file))
    }

    func testImageLoaderRefusesNonregularFilesWithoutBlocking() async throws {
        let fifo = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".png")
        XCTAssertEqual(mkfifo(fifo.path, 0o600), 0)
        addTeardownBlock { try? FileManager.default.removeItem(at: fifo) }
        for url in [fifo, FileManager.default.temporaryDirectory] {
            let refused = expectation(description: url.lastPathComponent)
            Task.detached {
                XCTAssertThrowsError(try ImageSurfaceLoader.readFile(url))
                refused.fulfill()
            }
            await fulfillment(of: [refused], timeout: 5)
        }
        // Lets a reader that did block on the FIFO go; with none this fails and does nothing.
        let writer = open(fifo.path, O_WRONLY | O_NONBLOCK)
        if writer >= 0 { close(writer) }
    }

    func testClosingTheSurfaceCancelsItsLocalReadWithoutPublishing() async throws {
        let file = try imageFile(size: 16)
        let inspected = expectation(description: "inspected")
        let finished = expectation(description: "reader finished")
        let resume = DispatchSemaphore(value: 0)
        let recovery = ImageSurfaceRecovery(load: { url, policy in
            do {
                let data = try await ImageSurfaceLoader.load(url, policy: policy, didInspect: {
                    inspected.fulfill()
                    XCTAssertEqual(resume.wait(timeout: .now() + 5), .success)
                })
                XCTFail("a cancelled read returned \(data.count) bytes")
                finished.fulfill()
                return data
            } catch {
                XCTAssertTrue(error is CancellationError, "\(error)")
                finished.fulfill()
                throw error
            }
        })
        recovery.open(file, policy: DisplayURLPolicy(allowedFolders: [FileManager.default.temporaryDirectory]))
        await fulfillment(of: [inspected], timeout: 5)
        let task = try XCTUnwrap(recovery.task)
        recovery.close()
        resume.signal()
        await fulfillment(of: [finished], timeout: 5)
        await task.value
        guard case .idle = recovery.phase else { return XCTFail("published after close") }
    }

    func testImageZoomIsClamped() {
        XCTAssertEqual(ImageSurfaceView.clamp(100), 8)
        XCTAssertEqual(ImageSurfaceView.clamp(0.01), 0.25)
        XCTAssertEqual(ImageSurfaceView.clamp(2), 2)
    }

    // MARK: - Text and table surfaces

    private let longCell = String(repeating: "a long table cell ", count: 12)
    private var sampleRows: [[String]] { [["ID", "Description"], ["1", "short"], ["22", longCell]] }
    private var sampleTable: String { sampleRows.map { $0.joined(separator: "\t") }.joined(separator: "\n") }

    func testColumnWidthsFollowContentWithinBounds() {
        for scale in [1.0, 1.6] {
            let widths = TableColumnLayout.widths(sampleRows, textScale: scale)
            XCTAssertEqual(widths.count, 2)
            XCTAssertEqual(widths[0], TableColumnLayout.minimumWidth * CGFloat(scale), accuracy: 0.5)
            XCTAssertEqual(widths[1], TableColumnLayout.maximumWidth * CGFloat(scale), accuracy: 0.5)
        }
        let fitted = TableColumnLayout.widths([["Name"], ["a medium sized value"]], textScale: 1)[0]
        XCTAssertGreaterThan(fitted, TableColumnLayout.minimumWidth)
        XCTAssertLessThan(fitted, TableColumnLayout.maximumWidth)
    }

    func testSmallTableIsTopLeadingAlignedAndUnclippedAtBothTextSizes() throws {
        for scale in [1.0, 1.6] {
            var frames: [TableCellPosition: CGRect] = [:]
            let view = TextSurfaceView(text: sampleTable, isTable: true, onCellFrame: { frames[$0] = $1 })
            try hosted(view, textScale: scale, scheme: .light, size: NSSize(width: 960, height: 640)) { _ in
                let widths = TableColumnLayout.widths(sampleRows, textScale: scale)
                XCTAssertEqual(frames.count, 6, "scale \(scale)")
                let first = try XCTUnwrap(frames[TableCellPosition(row: 0, column: 0)])
                XCTAssertEqual(first.minX, 0, accuracy: 1)
                XCTAssertEqual(first.minY, 0, accuracy: 1)
                for (row, cells) in sampleRows.enumerated() {
                    for (column, cell) in cells.enumerated() {
                        let frame = try XCTUnwrap(frames[TableCellPosition(row: row, column: column)])
                        let top = try XCTUnwrap(frames[TableCellPosition(row: 0, column: column)])
                        XCTAssertEqual(frame.minX, top.minX, accuracy: 0.5)
                        XCTAssertEqual(frame.width, widths[column] + 2 * TableColumnLayout.cellPadding, accuracy: 1)
                        let needed = (cell as NSString).boundingRect(
                            with: NSSize(width: widths[column], height: .greatestFiniteMagnitude),
                            options: [.usesLineFragmentOrigin, .usesFontLeading],
                            attributes: [.font: TableColumnLayout.font(header: row == 0, textScale: scale)]).height
                        // Half a line of tolerance for AppKit/SwiftUI line metrics; a lost line still fails.
                        XCTAssertGreaterThanOrEqual(frame.height + 8 * CGFloat(scale), needed + 2 * TableColumnLayout.cellPadding,
                                                    "clipped cell \(row),\(column) at \(scale)")
                    }
                }
                let short = try XCTUnwrap(frames[TableCellPosition(row: 1, column: 1)])
                let long = try XCTUnwrap(frames[TableCellPosition(row: 2, column: 1)])
                XCTAssertGreaterThan(long.height, short.height * 1.4)
                XCTAssertGreaterThanOrEqual(long.minY, short.maxY)
            }
        }
    }

    func testPlainTextScalesAndWrapsInsideTheWindow() throws {
        try hosted(TextSurfaceView(text: longCell, isTable: false), textScale: 1.6, scheme: .light,
                   size: NSSize(width: 320, height: 240)) { host in
            let text = try XCTUnwrap(textView(in: host))
            XCTAssertEqual(try XCTUnwrap(text.font).pointSize, SoftmaxDesignTokens.fontBody * 1.6, accuracy: 0.01)
            XCTAssertEqual(text.string, longCell)
            XCTAssertLessThanOrEqual(text.frame.width, try XCTUnwrap(text.enclosingScrollView).contentSize.width + 0.5)
            XCTAssertFalse(text.isAutomaticLinkDetectionEnabled)
            XCTAssertFalse(text.isAutomaticDataDetectionEnabled)
        }
    }

    func testTextAndTableContrastAt1xInLightAndDark() throws {
        for scheme in [ColorScheme.light, .dark] {
            for isTable in [false, true] {
                let content = isTable ? "WWWW\tMMMM\nWWWW\tMMMM" : "WWWW MMMM WWWW"
                try hosted(TextSurfaceView(text: content, isTable: isTable), textScale: 1, scheme: scheme,
                           size: NSSize(width: 320, height: 240)) { host in
                    let bitmap = try XCTUnwrap(NSBitmapImageRep(
                        bitmapDataPlanes: nil, pixelsWide: Int(host.bounds.width), pixelsHigh: Int(host.bounds.height),
                        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
                    bitmap.size = host.bounds.size
                    host.cacheDisplay(in: host.bounds, to: bitmap)
                    // The empty lower corner is window background; the ink is below the header.
                    let background = try luminance(bitmap, x: bitmap.pixelsWide - 8, y: bitmap.pixelsHigh - 8)
                    var best = 1.0
                    for y in 52..<120 {
                        for x in 0..<200 {
                            let pixel = try luminance(bitmap, x: x, y: y)
                            best = max(best, (max(pixel, background) + 0.05) / (min(pixel, background) + 0.05))
                        }
                    }
                    XCTAssertGreaterThanOrEqual(best, 4.5, "\(scheme) table: \(isTable)")
                    XCTAssertEqual(background < 0.5, scheme == .dark, "\(scheme) table: \(isTable)")
                }
            }
        }
    }

    func testDisplayWindowsHonourSettingsAndCascade() throws {
        let defaults = UserDefaults.standard
        let saved = ["textScale", "appearance"].map { ($0, defaults.object(forKey: $0)) }
        defer { for (key, value) in saved { defaults.set(value, forKey: key) } }
        defaults.set(1.6, forKey: "textScale")
        defaults.set("Dark", forKey: "appearance")

        let host = AppKitDisplaySurfaceHost()
        func open(_ content: DisplayContent) throws -> AppKitDisplaySurfaceWindow {
            try XCTUnwrap(host.makeWindow(id: UUID(), content: content, title: "Surface", onClosed: { _ in })
                as? AppKitDisplaySurfaceWindow)
        }
        let first = try open(.text("first"))
        defer { first.close() }
        let second = try open(.table(sampleTable))
        defer { second.close() }
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))

        let firstWindow = try XCTUnwrap(first.window)
        let secondWindow = try XCTUnwrap(second.window)
        XCTAssertNotEqual(firstWindow.frame.origin, secondWindow.frame.origin)
        XCTAssertEqual(firstWindow.effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]), .darkAqua)
        let text = try XCTUnwrap(textView(in: try XCTUnwrap(firstWindow.contentView)))
        XCTAssertEqual(try XCTUnwrap(text.font).pointSize, SoftmaxDesignTokens.fontBody * 1.6, accuracy: 0.01)
    }

    private func hosted(_ view: TextSurfaceView, textScale: Double, scheme: ColorScheme, size: NSSize,
                        check: (NSView) throws -> Void) throws {
        let host = NSHostingView(rootView: view
            .modifier(SoftmaxTheme())
            .environment(\.softmaxTextScale, textScale)
            .environment(\.colorScheme, scheme))
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        host.frame = NSRect(origin: .zero, size: size)
        window.orderBack(nil)
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
        window.display()
        try check(host)
    }

    private func textView(in view: NSView) -> NSTextView? {
        (view as? NSTextView) ?? view.subviews.lazy.compactMap { self.textView(in: $0) }.first
    }

    private func luminance(_ bitmap: NSBitmapImageRep, x: Int, y: Int) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ value: CGFloat) -> Double {
            value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
            + 0.0722 * linear(color.blueComponent)
    }
}

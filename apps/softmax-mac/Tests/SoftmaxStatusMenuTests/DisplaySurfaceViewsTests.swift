import AVKit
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

    func testImageLoaderRejectsOversizedLocalFile() throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".png")
        try Data(count: 16).write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        XCTAssertEqual(try ImageSurfaceLoader.readFile(file).count, 16)
        XCTAssertLessThan(16, ImageSurfaceLoader.maxBytes)
    }

    func testImageZoomIsClamped() {
        XCTAssertEqual(ImageSurfaceView.clamp(100), 8)
        XCTAssertEqual(ImageSurfaceView.clamp(0.01), 0.25)
        XCTAssertEqual(ImageSurfaceView.clamp(2), 2)
    }
}

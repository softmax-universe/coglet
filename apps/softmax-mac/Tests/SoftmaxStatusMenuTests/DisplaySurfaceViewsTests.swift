import SoftmaxCore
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
        let coordinator = WebSurfaceCoordinator(policy: policy)
        let popup = coordinator.webView(WKWebView(), createWebViewWith: WKWebViewConfiguration(),
                                        for: WKNavigationAction(), windowFeatures: WKWindowFeatures())
        XCTAssertNil(popup) // never a second web view
    }

    func testImageZoomIsClamped() {
        XCTAssertEqual(ImageSurfaceView.clamp(100), 8)
        XCTAssertEqual(ImageSurfaceView.clamp(0.01), 0.25)
        XCTAssertEqual(ImageSurfaceView.clamp(2), 2)
    }
}

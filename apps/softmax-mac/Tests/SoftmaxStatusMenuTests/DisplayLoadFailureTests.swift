import AVFoundation
import SoftmaxCore
import WebKit
import XCTest
@testable import Softmax

@MainActor
final class DisplayLoadFailureTests: XCTestCase {
    private func coordinator() -> WebSurfaceCoordinator {
        let coordinator = WebSurfaceCoordinator(policy: DisplayURLPolicy(allowedFolders: []))
        coordinator.load(URL(string: "https://example.com/page?secret=hidden")!)
        return coordinator
    }

    func testFailedProvisionalNavigationShowsHostOnly() {
        let coordinator = coordinator()
        let view = WKWebView()
        coordinator.webView(view, didFailProvisionalNavigation: nil,
                            withError: NSError(domain: NSURLErrorDomain, code: NSURLErrorCannotFindHost))
        XCTAssertEqual(coordinator.failure, "Unable to load page from example.com")
        coordinator.retry()
        XCTAssertNil(coordinator.failure)
    }

    func testCancelledAndPolicyInterruptedNavigationsDoNotShowFailure() {
        let coordinator = coordinator()
        let view = WKWebView()
        for error in [NSError(domain: NSURLErrorDomain, code: NSURLErrorCancelled),
                      NSError(domain: "WebKitErrorDomain", code: 102)] {
            coordinator.webView(view, didFailProvisionalNavigation: nil, withError: error)
            XCTAssertNil(coordinator.failure)
            coordinator.webView(view, didFail: nil, withError: error)
            XCTAssertNil(coordinator.failure)
        }
    }

    func testCommittedFailureAndProcessTerminationShowFailure() {
        let coordinator = coordinator()
        let view = WKWebView()
        coordinator.webView(view, didFail: nil,
                            withError: NSError(domain: NSURLErrorDomain, code: NSURLErrorNetworkConnectionLost))
        XCTAssertNotNil(coordinator.failure)
        coordinator.webView(view, didStartProvisionalNavigation: nil)
        XCTAssertNil(coordinator.failure)
        coordinator.webViewWebContentProcessDidTerminate(view)
        XCTAssertNotNil(coordinator.failure)
    }

    func testFailedPlayerItemRetryAndCloseRelease() throws {
        let session = MoviePlayerSession(url: URL(string: "https://example.com/video.mp4?secret=hidden")!)
        let player = try XCTUnwrap(session.player)
        let oldItem = try XCTUnwrap(player.currentItem)
        session.itemStatusChanged(.failed)
        XCTAssertEqual(session.failure, "Unable to load video from example.com")
        session.retry()
        XCTAssertNil(session.failure)
        XCTAssertFalse(player.currentItem === oldItem)
        session.stopAndRelease() // same cleanup invoked by both window close paths
        XCTAssertNil(session.player)
        XCTAssertNil(player.currentItem)
        XCTAssertTrue(session.released)
        session.itemStatusChanged(.failed)
        session.retry()
        session.stopAndRelease()
        XCTAssertNil(session.failure)
        XCTAssertNil(session.player)
    }

    func testMissingMovieItemObservationSetsFailure() async {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString + ".mp4")
        let session = MoviePlayerSession(url: url)
        defer { session.stopAndRelease() }
        session.play()
        for _ in 0..<100 {
            if session.failure != nil { break }
            try? await Task.sleep(for: .milliseconds(50))
        }
        XCTAssertEqual(session.player?.currentItem?.status, .failed)
        XCTAssertEqual(session.failure, "Unable to load video from \(url.lastPathComponent)")
    }

    func testSourceNamesNeverIncludeURLQueryOrParentPath() {
        XCTAssertEqual(displaySourceName(URL(string: "https://user:password@example.com/a?token=secret")!), "example.com")
        XCTAssertEqual(displaySourceName(URL(fileURLWithPath: "/private/folder/movie.mp4")), "movie.mp4")
    }
}

import Foundation
import XCTest
@testable import SoftmaxCore

private actor MediaReplies {
    var calls = 0
    var delays: [Duration] = []
    let failures: Int
    let headerOnly: Bool
    init(failures: Int, headerOnly: Bool = false) {
        self.failures = failures; self.headerOnly = headerOnly
    }
    func load(_ url: URL) -> WebHTTP.Response {
        calls += 1
        let busy = calls <= failures
        let body = busy && !headerOnly ? #"{"error":{"code":"cirrussearch-too-busy-error"}}"# : #"{"query":{"pages":{}}}"#
        return WebHTTP.Response(url: url, mime: "application/json", data: Data(body.utf8),
                                apiError: busy && headerOnly ? "cirrussearch-too-busy-error" : nil)
    }
    func sleep(_ delay: Duration) { delays.append(delay) }
}

final class WebSearchBusyTests: XCTestCase {
    @MainActor func testBusyRetriesForBothMediaKindsAndBothErrorForms() async throws {
        for kind in ["web.search_images", "web.search_videos"] {
            for headerOnly in [false, true] {
                let replies = MediaReplies(failures: 2, headerOnly: headerOnly)
                let reader = WebSearchReader { await replies.load($0) }
                reader.backoff = { await replies.sleep($0) }
                let results = try await reader.search("dogs", kind: kind, limit: 3)
                XCTAssertTrue(results.isEmpty)
                let calls = await replies.calls, delays = await replies.delays
                XCTAssertEqual(calls, 3)
                XCTAssertEqual(delays, [.milliseconds(250), .milliseconds(750)])
            }
        }
    }

    @MainActor func testExhaustionReturnsActionableToolError() async throws {
        let replies = MediaReplies(failures: 99)
        let reader = WebSearchReader { await replies.load($0) }
        reader.backoff = { await replies.sleep($0) }
        let tool = WebTools.toolSet(reader: reader).tools[1]
        let result = try await tool.perform(["query": "dogs"])
        XCTAssertEqual(result["error"] as? String, "Unavailable")
        XCTAssertTrue((result["message"] as? String)?.contains("web.search") == true)
        let calls = await replies.calls
        XCTAssertEqual(calls, 3)
    }

    @MainActor func testCancellationDuringBackoffDoesNotRetry() async throws {
        let replies = MediaReplies(failures: 99)
        let reader = WebSearchReader { await replies.load($0) }
        reader.backoff = { _ in throw CancellationError() }
        do {
            _ = try await reader.search("dogs", kind: "web.search_images", limit: 1)
            XCTFail("expected cancellation")
        } catch is CancellationError {} catch { XCTFail("\(error)") }
        let calls = await replies.calls
        XCTAssertEqual(calls, 1)
    }

    @MainActor func testOtherProviderErrorsAreNotRetried() async throws {
        let reader = WebSearchReader { url in
            WebHTTP.Response(url: url, mime: "application/json", data: Data(#"{"error":{"code":"badvalue"}}"#.utf8))
        }
        reader.backoff = { _ in XCTFail("unexpected retry") }
        do {
            _ = try await reader.search("dogs", kind: "web.search_images", limit: 1)
            XCTFail("expected failure")
        } catch WebToolFailure.unavailable {} catch { XCTFail("\(error)") }
    }

    func testHTTPPreservesMediaWikiErrorHeader() async throws {
        let response = try await WebHTTP.get(URL(string: "https://commons.wikimedia.org/w/api.php")!) { _ in
            Data("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMediaWiki-API-Error: cirrussearch-too-busy-error\r\n\r\n{}".utf8)
        }
        XCTAssertEqual(response.apiError, "cirrussearch-too-busy-error")
    }
}

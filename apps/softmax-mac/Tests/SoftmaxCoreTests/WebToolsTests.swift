import Foundation
import XCTest
@testable import SoftmaxCore

final class WebToolsTests: XCTestCase {
    func testPendingDNSCancellationReleasesEveryResolution() async {
        let dns = PendingWebDNS()
        for _ in 0..<20 {
            let started = expectation(description: "DNS entered")
            let settled = expectation(description: "cancelled request settled")
            let network = WebHTTP.Network(resolve: { _ in try await dns.resolve(started) }, transfer: { _, _, _ in
                XCTFail("curl started during pending DNS"); return Data()
            })
            let task = Task {
                defer { settled.fulfill() }
                do { _ = try await WebHTTP.get(URL(string: "https://example.org")!, network: network); XCTFail("accepted") }
                catch is CancellationError {} catch { XCTFail("\(error)") }
            }
            await fulfillment(of: [started], timeout: 1)
            task.cancel()
            await fulfillment(of: [settled], timeout: 1)
            let active = await dns.active
            XCTAssertEqual(active, 0)
        }
        let released = await dns.released
        XCTAssertEqual(released, 20)
    }

    func testPendingDNSDeadlineReleasesResolverWithoutCurl() async {
        let dns = PendingWebDNS()
        let started = expectation(description: "DNS entered")
        let timer = PendingWebDNS()
        let armed = expectation(description: "deadline armed")
        let settled = expectation(description: "deadline settled")
        let network = WebHTTP.Network(resolve: { _ in try await dns.resolve(started) }, sleep: { _ in
            _ = try await timer.resolve(armed)
        }, transfer: { _, _, _ in XCTFail("curl started"); return Data() })
        let task = Task {
            defer { settled.fulfill() }
            do { _ = try await WebHTTP.get(URL(string: "https://example.org")!, network: network); XCTFail("accepted") }
            catch WebToolFailure.unavailable {} catch { XCTFail("\(error)") }
        }
        await fulfillment(of: [started, armed], timeout: 1)
        await timer.expire()
        await fulfillment(of: [settled], timeout: 1)
        task.cancel()
        let active = await dns.active
        XCTAssertEqual(active, 0)
        let released = await dns.released
        XCTAssertEqual(released, 1)
    }

    func testResolvedAddressesAreAllCheckedAndPinned() async throws {
        for addresses in [["10.0.0.1"], ["93.184.216.34", "10.0.0.1"], []] {
            let network = WebHTTP.Network(resolve: { _ in addresses }, transfer: { _, _, _ in
                XCTFail("unsafe resolution launched curl"); return Data()
            })
            do { _ = try await WebHTTP.get(URL(string: "https://example.org")!, network: network); XCTFail("accepted") }
            catch WebToolFailure.invalidURL {} catch { XCTFail("\(error)") }
        }
        let network = WebHTTP.Network(resolve: { host in
            XCTAssertEqual(host, "example.org")
            return ["93.184.216.34", "192.0.78.24"]
        }, transfer: { url, address, budget in
            XCTAssertEqual(url.host, "example.org")
            XCTAssertEqual(address, "93.184.216.34")
            XCTAssertGreaterThan(budget, 0)
            XCTAssertLessThanOrEqual(budget, 15)
            return Data("HTTP/1.1 200 OK\r\n\r\nok".utf8)
        })
        let response = try await WebHTTP.get(URL(string: "https://example.org")!, network: network)
        XCTAssertEqual(response.data, Data("ok".utf8))
    }

    func testDeadlineExhaustedBeforeRedirectHop() async {
        let clock = WebTestClock()
        let network = WebHTTP.Network(resolve: { _ in
            clock.resolved()
            return ["93.184.216.34"]
        }, now: { clock.now }, transfer: { _, _, budget in
            XCTAssertEqual(budget, 15)
            clock.advance()
            return Data("HTTP/1.1 302 Found\r\nLocation: /next\r\n\r\n".utf8)
        })
        do { _ = try await WebHTTP.get(URL(string: "https://example.org")!, network: network); XCTFail("accepted") }
        catch WebToolFailure.unavailable {} catch { XCTFail("\(error)") }
        XCTAssertEqual(clock.resolutions, 1)
    }

    func testPublicURLAdmissionAndAddressRanges() throws {
        XCTAssertEqual(try WebTools.publicURL("https://example.org/cat.jpg").host, "example.org")
        for raw in ["http://example.org", "https://localhost", "https://127.0.0.1", "https://10.0.0.1",
                    "https://[::1]/", "https://user:pass@example.org", "file:///tmp/cat", "https://box.local",
                    "https://example.org:8443", "https://2130706433/", "https://127.1/"] {
            XCTAssertThrowsError(try WebTools.publicURL(raw), raw)
        }
        for ip in ["0.1.2.3", "10.1.2.3", "127.0.0.1", "100.64.1.1", "169.254.169.254", "172.16.0.1",
                   "192.168.1.1", "192.0.0.1", "198.18.0.1", "224.0.0.1", "255.255.255.255", "203.0.113.1"] {
            XCTAssertFalse(WebHTTP.isPublicIPv4(ip), ip)
        }
        for ip in ["93.184.216.34", "192.0.78.24", "192.0.1.1", "192.0.3.1", "192.0.255.255"] {
            XCTAssertTrue(WebHTTP.isPublicIPv4(ip), ip)
        }
        for ip in ["192.0.0.0", "192.0.0.255", "192.0.2.0", "192.0.2.255"] {
            XCTAssertFalse(WebHTTP.isPublicIPv4(ip), ip)
        }
    }

    func testExtractDoesNotExecuteOrRetainScriptsAndBoundsBytes() {
        XCTAssertEqual(WebText.extract("<h1>Cat &amp; dog</h1><script>bad()</script><style>evil</style><!-- hidden -->", html: true), "Cat & dog")
        XCTAssertLessThanOrEqual(WebText.extract(String(repeating: "猫", count: 8000), html: false).utf8.count, 8_000)
        XCTAssertEqual(WebText.extract("<b>literal</b>", html: false), "<b>literal</b>")
    }

    func testScriptAndStyleRawTextPreservesFollowingArticle() {
        for source in [
            "<script>for(i=0;i<n;i++){}; if(a < b) bad()</script><p>Article</p>",
            "<ScRiPt><!-- a < b; i<n; '</scripture>'; --></sCrIpT ><p>Article</p>",
            "<style>/* a < b; '<x'; '</stylesheet>' */</STYLE><p>Article</p>"
        ] {
            XCTAssertEqual(WebText.extract(source, html: true), "Article", source)
        }
        let hostile = "<script>" + String(repeating: "a < b; i<n; </scripture>", count: 20_000)
        let start = Date()
        XCTAssertEqual(WebText.extract(hostile, html: true), "")
        XCTAssertLessThan(Date().timeIntervalSince(start), 2)
        XCTAssertEqual(WebText.extract(hostile + "</script><p>Article</p>", html: true), "Article")
    }

    func testExtractionReportsActualTextTruncation() {
        let small = WebText.extractResult("<script>" + String(repeating: "x", count: 9000) + "</script><p>Hi</p>", html: true)
        XCTAssertEqual(small.text, "Hi")
        XCTAssertFalse(small.truncated)
        for (source, limit, expected, truncated) in [
            ("hello", 5, "hello", false), ("hello!", 5, "hello", true),
            ("猫猫", 5, "猫", true), ("", 0, "", false), ("a", 0, "", true)
        ] {
            let result = WebText.extractResult(source, html: false, limit: limit)
            XCTAssertEqual(result.text, expected)
            XCTAssertEqual(result.truncated, truncated)
        }
    }

    func testUnterminatedHTMLIsLinearAndSuppressesHiddenContent() {
        for opener in ["<", "<!--", "<script>", "<style>", "<noscript>", "<template>"] {
            let hostile = String(repeating: opener, count: 524_288 / opener.utf8.count)
            let start = Date()
            XCTAssertEqual(WebText.extract(hostile, html: true), "")
            XCTAssertLessThan(Date().timeIntervalSince(start), 2, opener)
        }
        XCTAssertEqual(WebText.extract("before<script>secret", html: true), "before")
        XCTAssertEqual(WebText.extract("<p title='>'>visible</p>", html: true), "visible")
    }

    @MainActor func testCatalogValidationAndRegistryDisable() async throws {
        let defaults = UserDefaults(suiteName: UUID().uuidString)!
        let registry = PluginRegistry(defaults: defaults)
        registry.register(WebTools.descriptor)
        XCTAssertTrue(registry.isEnabled(WebTools.pluginID))
        registry.setEnabled(false, id: WebTools.pluginID)
        XCTAssertFalse(registry.isEnabled(WebTools.pluginID))
        let fake = FakeWebReader()
        let tools = WebTools.toolSet(reader: fake).tools
        XCTAssertEqual(tools.map(\.name), WebTools.names)
        for name in WebTools.names { XCTAssertTrue(AgentToolName.handles(name)) }
        let search = tools[0]
        for args: [String: Any] in [["query": "cat", "limit": true], ["query": "cat", "limit": 6],
                                   ["query": "cat", "limit": "2"], ["query": " "], ["query": "cat", "other": 1]] {
            do { _ = try await search.perform(args); XCTFail("invalid call accepted") } catch {}
        }
        XCTAssertEqual(fake.calls, 0)
        let answer = try await search.perform(["query": "cat", "limit": 1])
        XCTAssertEqual((answer["untrusted_results"] as? [[String: Any]])?.count, 1)
        XCTAssertEqual(fake.calls, 1)
        do { _ = try await tools[3].perform(["url": "file:///tmp/private"]); XCTFail() } catch {}
    }

    @MainActor func testRSSAndMediaFixtures() async throws {
        let rss = Data("<rss><channel><item><title>Cat</title><link>https://example.org/cat</link><description>A cat</description></item><item><title>local</title><link>http://localhost</link></item></channel></rss>".utf8)
        let reader = WebSearchReader { url in
            XCTAssertEqual(url.host, "www.bing.com")
            XCTAssertTrue(url.absoluteString.contains("format=rss"))
            return WebHTTP.Response(url: url, mime: "application/rss+xml", data: rss)
        }
        let results = try await reader.search("cat & dog", kind: "web.search", limit: 3)
        XCTAssertEqual(results.count, 1)
        XCTAssertEqual(results[0]["url"] as? String, "https://example.org/cat")
        let media = Data(#"{"query":{"pages":{"1":{"index":1,"title":"File:Cat.jpg","imageinfo":[{"url":"https://upload.wikimedia.org/cat.jpg","thumburl":"https://upload.wikimedia.org/thumb.jpg","descriptionurl":"https://commons.wikimedia.org/wiki/File:Cat.jpg","mime":"image/jpeg","width":3000,"height":2000,"thumbwidth":1200,"thumbheight":800}]}}}}"#.utf8)
        let images = WebSearchReader { url in WebHTTP.Response(url: url, mime: "application/json", data: media) }
        let found = try await images.search("cat", kind: "web.search_images", limit: 5)
        XCTAssertEqual(found.count, 1)
        XCTAssertEqual(found[0]["width"] as? Int, 1200)
        XCTAssertEqual(found[0]["display_kind"] as? String, "image")
        let direct = try XCTUnwrap(found[0]["display_url"] as? String)
        XCTAssertNoThrow(try DisplayURLPolicy.standard().validate(direct).get())
        let video = Data(#"{"query":{"pages":{"1":{"title":"File:Cat.webm","imageinfo":[{"url":"https://upload.wikimedia.org/cat.webm","descriptionurl":"https://commons.wikimedia.org/wiki/File:Cat.webm","mime":"video/webm","duration":12.5,"width":640,"height":480}]}}}}"#.utf8)
        let videos = WebSearchReader { url in WebHTTP.Response(url: url, mime: "application/json", data: video) }
        let clips = try await videos.search("cat", kind: "web.search_videos", limit: 1)
        XCTAssertEqual(clips[0]["duration_seconds"] as? Double, 12.5)
        XCTAssertEqual(clips[0]["display_kind"] as? String, "web")
        XCTAssertEqual(clips[0]["watch_url"] as? String, clips[0]["display_url"] as? String)
    }

    func testRedirectPolicyAndWireBounds() async throws {
        for target in ["http://example.org", "https://127.0.0.1", "file:///tmp/private", "https://user:pass@example.org"] {
            do {
                _ = try await WebHTTP.get(URL(string: "https://example.org")!) { url in
                    XCTAssertEqual(url.host, "example.org")
                    return Data("HTTP/1.1 302 Found\r\nLocation: \(target)\r\n\r\n".utf8)
                }
                XCTFail("redirect accepted")
            } catch {}
        }
        let redirected = try await WebHTTP.get(URL(string: "https://example.org/start")!) { url in
            if url.path == "/start" { return Data("HTTP/1.1 302 Found\r\nLocation: /end\r\n\r\n".utf8) }
            return Data("HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nSet-Cookie: a=b\r\nSet-Cookie: c=d\r\n\r\nhello".utf8)
        }
        XCTAssertEqual(redirected.url.path, "/end")
        XCTAssertEqual(redirected.mime, "text/plain")
        XCTAssertEqual(String(data: redirected.data, encoding: .utf8), "hello")
        do {
            _ = try await WebHTTP.get(URL(string: "https://example.org")!) { _ in
                Data("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n".utf8) + Data(repeating: 65, count: WebHTTP.maxBytes + 1)
            }
            XCTFail("oversize accepted")
        } catch WebToolFailure.tooLarge {} catch { XCTFail("\(error)") }
        do {
            _ = try await WebHTTP.get(URL(string: "https://example.org")!) { _ in
                Data("HTTP/1.1 302 Found\r\nLocation: /loop\r\n\r\n".utf8)
            }
            XCTFail("redirect loop accepted")
        } catch {}
    }

    func testInformationalResponsesPrecedeTheFinalResponse() async throws {
        let hints = "HTTP/2 103 \r\nLink: </a.css>; rel=preload\r\nLocation: https://127.0.0.1\r\n\r\n"
        let url = URL(string: "https://example.org")!
        let response = try await WebHTTP.get(url) { _ in
            Data(("HTTP/1.1 100 Continue\r\n\r\n" + hints + "HTTP/2 200 \r\nContent-Type: text/plain\r\n\r\nhello").utf8)
        }
        XCTAssertEqual(response.mime, "text/plain")
        XCTAssertEqual(String(data: response.data, encoding: .utf8), "hello")
        let refused = [
            hints,  // no final response
            hints + "HTTP/2 302 \r\nLocation: https://127.0.0.1\r\n\r\n",
            String(repeating: hints, count: 16_384 / hints.utf8.count + 2) + "HTTP/2 200 \r\n\r\nhello",
            "HTTP/1.1 101 Switching Protocols\r\n\r\nHTTP/1.1 200 OK\r\n\r\nhello"
        ]
        for wire in refused {
            do {
                _ = try await WebHTTP.get(url) { _ in Data(wire.utf8) }
                XCTFail("accepted \(wire.prefix(40))")
            } catch {}
        }
    }

    @MainActor func testFetchMIMEAndExtraction() async throws {
        let url = URL(string: "https://example.org/")!
        let reader = WebSearchReader { url in
            WebHTTP.Response(url: url, mime: "text/html", data: Data("<p>Hello</p><script>evil</script>".utf8))
        }
        let result = try await reader.fetch(url)
        XCTAssertEqual(result["untrusted_text"] as? String, "Hello")
        XCTAssertEqual(result["truncated"] as? Bool, false)
        for (body, expectedText, truncated) in [
            ("<script>" + String(repeating: "x", count: 9000) + "</script><p>Hi</p>", "Hi", false),
            (String(repeating: "a", count: 8_000), String(repeating: "a", count: 8_000), false),
            (String(repeating: "猫", count: 3_000), String(repeating: "猫", count: 2_666), true)
        ] {
            let fixture = WebSearchReader { url in
                WebHTTP.Response(url: url, mime: "text/html", data: Data(body.utf8))
            }
            let fetched = try await fixture.fetch(url)
            XCTAssertEqual(fetched["untrusted_text"] as? String, expectedText)
            XCTAssertEqual(fetched["truncated"] as? Bool, truncated)
        }
        let binary = WebSearchReader { url in WebHTTP.Response(url: url, mime: "image/png", data: Data()) }
        do { _ = try await binary.fetch(url); XCTFail() } catch WebToolFailure.unsupportedContent {} catch { XCTFail("\(error)") }
    }
}

private actor PendingWebDNS {
    private var pending: CheckedContinuation<[String], Error>?
    private var cancelled = false
    var active = 0
    var released = 0

    func resolve(_ started: XCTestExpectation) async throws -> [String] {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                guard !cancelled else { continuation.resume(throwing: CancellationError()); return }
                pending = continuation
                active += 1
                started.fulfill()
            }
        } onCancel: { Task { await self.cancel() } }
    }

    func cancel() {
        cancelled = true
        if let pending {
            self.pending = nil
            active -= 1
            released += 1
            pending.resume(throwing: CancellationError())
        }
        // Each instance can be reused after cleanup, as the production resolver can.
        cancelled = false
    }

    func expire() {
        let continuation = pending
        pending = nil
        active -= 1
        continuation?.resume(returning: [])
    }
}

private final class WebTestClock: @unchecked Sendable {
    private let lock = NSLock()
    private var time: TimeInterval = 0
    private var count = 0
    var now: TimeInterval { lock.lock(); defer { lock.unlock() }; return time }
    var resolutions: Int { lock.lock(); defer { lock.unlock() }; return count }
    func advance() { lock.lock(); time += 15; lock.unlock() }
    func resolved() { lock.lock(); count += 1; lock.unlock() }
}

@MainActor private final class FakeWebReader: WebReading {
    var calls = 0
    func search(_ query: String, kind: String, limit: Int) async throws -> [[String: Any]] {
        calls += 1
        return [["title": "cat"], ["title": "dog"]]
    }
    func fetch(_ url: URL) async throws -> [String: Any] { calls += 1; return ["untrusted_text": "hello"] }
}

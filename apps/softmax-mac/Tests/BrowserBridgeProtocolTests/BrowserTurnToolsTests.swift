import XCTest
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxBrowser)
import SoftmaxBrowser
#endif

/// The paired router's Chrome calls, run against a scripted extension.
@MainActor
final class BrowserTurnToolsTests: XCTestCase {
    private struct NoConsent: BrowserConsentPresenting {
        func requestConsent(_ request: BrowserConsentRequest) async -> Bool { false }
        func cancelAll() async {}
    }
    private actor Inbox {
        var adapter: BrowserBridgeAdapter?
        var generation: UInt64 = 0
        func set(_ adapter: BrowserBridgeAdapter, _ generation: UInt64) { self.adapter = adapter; self.generation = generation }
        func deliver(_ data: Data) async { await adapter?.receive(data, generation: generation) }
    }
    /// Answers every request, except the operations in `silent`.
    private final class Extension: BrowserBridgeTransport, @unchecked Sendable {
        let inbox = Inbox()
        let log = LockedBox<[String]>([])
        let silent = LockedBox<Set<String>>([])
        let lostTab = LockedBox(false)
        func send(_ data: Data) throws {
            let message = try BrowserJSON.parse(data, maxBytes: 1_000_000)
            guard let id = message["id"]?.stringValue, let operation = message["operation"]?.stringValue else {
                log.mutate { $0.append("kill") }
                return
            }
            log.mutate { $0.append(operation) }
            guard !silent.value.contains(operation) else { return }
            let page = BrowserJSON.object(["tab_id": .int(7), "nav_seq": .int(1), "title": .string("Lamps")])
            let lost = lostTab.value && operation == "browser.snapshot"
            let error = BrowserJSON.object(["code": .string("cancelled"), "message": .string("browser ownership changed")])
            let reply = try BrowserJSON.object(lost ? ["id": .string(id), "error": error] : ["id": .string(id), "result": page]).serialized()
            Task { await inbox.deliver(reply) }
        }
        func close() {}
    }

    private var turn: String?
    private var lamp: [String: Any] { ["url": "https://shop.example/lamps"] }

    private func rig(connected: Bool = true) async -> (BrowserTurnTools, BrowserBridgeAdapter, Extension) {
        let adapter = BrowserBridgeAdapter(
            policy: { BrowserPolicySnapshot(allowedOrigins: ["https://shop.example"], blockedOrigins: ["https://blocked.example"]) },
            consent: NoConsent(), requestTimeoutNs: 5_000_000_000)
        let chrome = Extension()
        if connected { await chrome.inbox.set(adapter, await adapter.attach(chrome)) }
        return (BrowserTurnTools(adapter: { adapter }, currentTurn: { [unowned self] in self.turn }), adapter, chrome)
    }
    private func code(_ result: [String: Any]) -> String? { result["error"] as? String }
    private func wait(for chrome: Extension, _ ready: ([String]) -> Bool) async throws {
        for _ in 0..<400 where !ready(chrome.log.value) { try await Task.sleep(nanoseconds: 5_000_000) }
        XCTAssertTrue(ready(chrome.log.value), "\(chrome.log.value)")
    }

    func testOneTurnIsOneTaskAndEndsWithIt() async throws {
        let (tools, _, chrome) = await rig()
        turn = "a"
        let page = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertEqual(page["title"] as? String, "Lamps")
        _ = await tools.perform("browser.snapshot", ["tab_id": 7, "max_nodes": 256], turn: "a")
        turn = nil
        tools.turnChanged()
        try await wait(for: chrome) { $0.last == "task.end" }
        XCTAssertEqual(chrome.log.value, ["task.begin", "browser.open", "browser.snapshot", "task.end"])
        // A call the router sends for the finished turn never reaches Chrome.
        let late = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertEqual(code(late), "cancelled")
        XCTAssertEqual(chrome.log.value.count, 4)
    }

    func testRefusesWithoutReachingChrome() async {
        let (tools, _, chrome) = await rig()
        turn = "a"
        let cases: [(String, [String: Any], String?, String)] = [
            ("browser.open", ["url": "https://elsewhere.example/"], "a", "site_not_allowed"),
            ("browser.open", lamp, "b", "cancelled"),
            ("browser.open", lamp, nil, "cancelled"),
            ("browser.commit", ["tab_id": 7], "a", "unsupported"),
            ("browser.history", [:], "a", "unsupported"), ("browser.cookies", ["origin": "https://shop.example"], "a", "unsupported")
        ]
        for (operation, arguments, turn, expected) in cases {
            let result = await tools.perform(operation, arguments, turn: turn)
            XCTAssertEqual(code(result), expected, operation)
        }
        XCTAssertEqual(chrome.log.value, [])
        // Blocked by the person: not something to suggest allowing.
        let blocked = await tools.perform("browser.open", ["url": "https://blocked.example/"], turn: "a")
        XCTAssertEqual(code(blocked), "permission_denied")
        XCTAssertFalse(chrome.log.value.contains("browser.open"))
    }

    func testReportsAMissingConnection() async {
        let (tools, _, _) = await rig(connected: false)
        turn = "a"
        let result = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertEqual(code(result), "not_connected")
    }

    func testStopEndsBrowsingForThatTurnOnly() async {
        let (tools, adapter, chrome) = await rig()
        turn = "a"
        _ = await tools.perform("browser.open", lamp, turn: "a")
        await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false)
        for _ in 0..<2 {
            let stopped = await tools.perform("browser.open", lamp, turn: "a")
            XCTAssertEqual(code(stopped), "cancelled")
        }
        XCTAssertEqual(chrome.log.value, ["task.begin", "browser.open"])
        turn = "b"
        tools.turnChanged()
        let next = await tools.perform("browser.open", lamp, turn: "b")
        XCTAssertEqual(next["title"] as? String, "Lamps")
    }

    func testALostTabIsNotAStop() async {
        let (tools, _, chrome) = await rig()
        turn = "a"
        _ = await tools.perform("browser.open", lamp, turn: "a")
        chrome.lostTab.mutate { $0 = true }
        let lost = await tools.perform("browser.snapshot", ["tab_id": 7, "max_nodes": 256], turn: "a")
        XCTAssertEqual(code(lost), "tab_lost")
        let again = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertEqual(again["title"] as? String, "Lamps")
    }

    func testStopWhileStartingIsNotRetried() async throws {
        let (tools, adapter, chrome) = await rig()
        chrome.silent.mutate { $0 = ["task.begin"] }
        turn = "a"
        let first = Task { self.code(await tools.perform("browser.open", self.lamp, turn: "a")) }
        try await wait(for: chrome) { $0 == ["task.begin"] }
        await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false)
        let stopped = await first.value
        XCTAssertEqual(stopped, "cancelled")
        chrome.silent.mutate { $0 = [] }
        let retry = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertEqual(code(retry), "cancelled")
        XCTAssertEqual(chrome.log.value, ["task.begin"])
    }

    func testANewTurnInterruptsACallInFlight() async throws {
        let (tools, _, chrome) = await rig()
        chrome.silent.mutate { $0 = ["browser.open"] }
        turn = "a"
        let first = Task { self.code(await tools.perform("browser.open", self.lamp, turn: "a")) }
        try await wait(for: chrome) { $0.last == "browser.open" }
        turn = "b"
        tools.turnChanged()
        let interrupted = await first.value
        XCTAssertEqual(interrupted, "cancelled")
        chrome.silent.mutate { $0 = [] }
        let next = await tools.perform("browser.open", lamp, turn: "b")
        XCTAssertEqual(next["title"] as? String, "Lamps")
        XCTAssertEqual(chrome.log.value, ["task.begin", "browser.open", "kill", "task.end", "task.begin", "browser.open"])
    }

    func testCatalogOffersNoCommit() {
        let names = BrowserTurnTools.catalog.compactMap { $0["name"] as? String }
        XCTAssertEqual(names, ["browser.batch", "browser.close", "browser.extract", "browser.keep", "browser.open", "browser.snapshot"])
    }
}

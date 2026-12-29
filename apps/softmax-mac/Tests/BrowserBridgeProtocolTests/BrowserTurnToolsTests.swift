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
    /// The person: answers each card with `answer`, or leaves it open while that is nil.
    private actor Person: BrowserConsentPresenting {
        private(set) var cards: [BrowserConsentRequest] = []
        private var answer: Bool?
        private var open: [CheckedContinuation<Bool, Never>] = []
        init(_ answer: Bool?) { self.answer = answer }
        func requestConsent(_ request: BrowserConsentRequest) async -> Bool {
            cards.append(request)
            if let answer { return answer }
            return await withCheckedContinuation { open.append($0) }
        }
        func cancelAll() { open.forEach { $0.resume(returning: false) }; open = [] }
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
        let unknown = LockedBox<Set<String>>([])
        let silent = LockedBox<Set<String>>([])
        let lostTab = LockedBox(false)
        /// Joins without returning a page, as extensions did before ADR-0061.
        let oldJoin = LockedBox(false)
        let badBatch = LockedBox(false)
        /// What a named action reads back, and how its one batch ends.
        let batch = LockedBox<[String: BrowserJSON]?>(nil)
        let editChanged = LockedBox<Int64>(1)
        /// The page that a picture is of.
        let seenURL = LockedBox("https://shop.example/lamps")
        /// Arms a held policy lookup only after the picture request was dispatched.
        let onLook = LockedBox<(@Sendable () -> Void)?>(nil)
        /// Prepares a script like any step it does not know, as extensions did before ADR-0073.
        let oldScripts = LockedBox(false)
        let sent = LockedBox<[BrowserJSON]>([])
        let attention = LockedBox<[String: BrowserJSON]?>(nil)
        /// `permission_denied` with this text, by operation.
        let refused = LockedBox<[String: String]>([:])
        func send(_ data: Data) throws {
            let message = try BrowserJSON.parse(data, maxBytes: 1_000_000)
            guard let id = message["id"]?.stringValue, let operation = message["operation"]?.stringValue else {
                log.mutate { $0.append("kill") }
                return
            }
            log.mutate { $0.append(operation) }
            sent.mutate { $0.append(message) }
            guard !silent.value.contains(operation) else { return }
            if unknown.value.contains(operation) {
                return answer(["id": .string(id), "error": .object(["code": .string("unsupported"), "message": .string("unknown browser operation")])])
            }
            if let reason = refused.value[operation] {
                return answer(["id": .string(id), "error": .object(["code": .string("permission_denied"), "message": .string(reason)])])
            }
            if let result = result(operation, message) { return answer(["id": .string(id), "result": .object(result)]) }
            let page = BrowserJSON.object(["tab_id": .int(7), "nav_seq": .int(1), "title": .string("Lamps")])
            let lost = lostTab.value && operation == "browser.snapshot"
            let error = BrowserJSON.object(["code": .string("cancelled"), "message": .string("browser ownership changed")])
            answer(lost ? ["id": .string(id), "error": error] : ["id": .string(id), "result": page])
        }
        private func answer(_ reply: [String: BrowserJSON]) {
            guard let data = try? BrowserJSON.object(reply).serialized() else { return }
            Task { await inbox.deliver(data) }
        }
        private func result(_ operation: String, _ message: BrowserJSON) -> [String: BrowserJSON]? {
            switch operation {
            case "browser.tabs":
                let notes = attention.value.map { ["attention": BrowserJSON.object($0)] } ?? [:]
                return notes.merging(["connected": .bool(true), "browser": .string("Chromium"), "tabs": .array([])]) { $1 }
            case "task.list_tabs", "task.arrange_tabs":
                let urls: [(Int64, String)] = [(4, "https://shop.example/"), (5, "file:///private"), (6, "chrome://newtab/")]
                let tabs = urls.map { id, url in
                    BrowserJSON.object(["tab_id": .int(id), "url": .string(url), "title": .string("T")])
                }
                return ["tabs": .array(tabs), "left_out": .int(0), "can_reopen": .int(1), "done": .int(1), "asked": .int(1)]
            case "browser.prepare_commit":
                let script = message["args"]?["step"]?["kind"]?.stringValue == "script" && !oldScripts.value
                return ["origin": .string("https://shop.example"), "target": .string(script ? "script of 2 lines" : "target"), "action": .string("act"),
                        "nonce": .string("nonce-0123456789abcdef"), "nav_seq": message["args"]?["nav_seq"] ?? .null]
            case "browser.commit" where message["args"]?["step"]?["kind"]?.stringValue == "script":
                return ["tab_id": .int(7), "nav_seq": .int(1), "url": .string("https://shop.example/lamps"), "extra": .string("x"),
                        "script": .object(["ok": .bool(true), "text": .string("5 rows"), "extra": .string("x")])]
            case "browser.commit":
                return ["tab_id": .int(7), "nav_seq": .int(1), "url": .string("https://shop.example/lamps")]
            case "task.join_active", "task.join_earlier":
                return oldJoin.value ? [:] : ["tab_id": .int(3), "nav_seq": .int(1), "title": .string("Open"), "truncated": .bool(false),
                                              "url": .string("https://shop.example/open"), "owned": .bool(operation == "task.join_earlier")]
            case "task.look":
                onLook.value?()
                return ["tab_id": .int(3), "url": .string(seenURL.value), "data": .string("cGljdHVyZQ"), "extra": .string("x")]
            case "browser.edit":
                return badBatch.value ? [:] : ["tab_id": .int(3), "nav_seq": .int(1),
                    "stop": .string("done"), "completed": .int(1), "changed": .int(editChanged.value),
                    "undoable": .int(1)]
            case "browser.batch":
                if let ends = batch.value { return ends }
                return badBatch.value ? [:] : ["tab_id": .int(3), "nav_seq": .int(1)]
            case "browser.history": return ["visits": .array([]), "truncated": .bool(false)]
            case "browser.cookies": return ["cookies": .array([]), "truncated": .bool(false)]
            default: return nil
            }
        }
        func close() {}
    }

    private var turn: String?
    private var wholeTasks = true
    private var lamp: [String: Any] { ["url": "https://shop.example/lamps"] }

    private var receipt: [String: Any] {
        ["tab_id": 7, "nav_seq": 1, "url": "https://shop.example/receipt.pdf", "summary": "Save the receipt"]
    }

    private let blocked = LockedBox(["https://blocked.example"])
    private func rig(connected: Bool = true, person: Person = Person(false),
                     allowed: [String] = ["https://shop.example"], allSites: Bool = false,
                     timeoutNs: UInt64 = 5_000_000_000, fileCardNs: UInt64 = BrowserBridgeAdapter.fileCardNs) async -> (BrowserTurnTools, BrowserBridgeAdapter, Extension) {
        let adapter = BrowserBridgeAdapter(
            policy: { [blocked] in BrowserPolicySnapshot(allSites: allSites, allowedOrigins: allowed, blockedOrigins: blocked.value) },
            consent: person, requestTimeoutNs: timeoutNs, fileCardNs: fileCardNs)
        let chrome = Extension()
        if connected { await chrome.inbox.set(adapter, await adapter.attach(chrome)) }
        return (BrowserTurnTools(adapter: { adapter }, currentTurn: { [unowned self] in self.turn },
                                 wholeTasks: { [unowned self] in self.wholeTasks }), adapter, chrome)
    }
    private func code(_ result: [String: Any]) -> String? { result["error"] as? String }
    private func wait(for chrome: Extension, _ ready: ([String]) -> Bool) async throws {
        for _ in 0..<400 where !ready(chrome.log.value) { try await Task.sleep(nanoseconds: 5_000_000) }
        XCTAssertTrue(ready(chrome.log.value), "\(chrome.log.value)")
    }

    func testQuitBrowserLaunchesOnceAndProceedsAfterConnection() async throws {
        let (_, adapter, chrome) = await rig(connected: false)
        var launches = 0
        let tools = BrowserTurnTools(adapter: { adapter }, currentTurn: { self.turn }, wholeTasks: { true },
            launchBrowser: {
                launches += 1
                Task {
                    try? await Task.sleep(for: .milliseconds(30))
                    await chrome.inbox.set(adapter, await adapter.attach(chrome))
                }
                return true
            })
        turn = "a"
        let result = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertNil(code(result))
        XCTAssertEqual(launches, 1)
        XCTAssertEqual(chrome.log.value, ["task.begin", "browser.open"])
        _ = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertEqual(launches, 1)
    }

    func testNoLaunchCandidateAndOtherOperationsStayNotConnected() async {
        let (_, adapter, _) = await rig(connected: false)
        // The injected launcher returns false both when an enabled browser is already
        // running and when Settings has none enabled. Neither condition starts a wait.
        for candidate in ["already running", "none enabled"] {
            var checks = 0
            let tools = BrowserTurnTools(adapter: { adapter }, currentTurn: { self.turn }, wholeTasks: { true },
                launchBrowser: { checks += 1; return false })
            turn = candidate
            let snapshot = await tools.perform("browser.snapshot", ["tab_id": 7], turn: turn)
            XCTAssertEqual(code(snapshot), "not_connected")
            XCTAssertEqual(checks, 0)
            let opened = await tools.perform("browser.open", lamp, turn: turn)
            XCTAssertEqual(code(opened), "not_connected")
            let repeated = await tools.perform("browser.open", lamp, turn: turn)
            XCTAssertEqual(code(repeated), "not_connected")
            XCTAssertEqual(checks, 1)
        }
    }

    func testStartupTimeoutDoesNotLaunchAgainInTurn() async {
        let (_, adapter, _) = await rig(connected: false)
        var launches = 0
        let tools = BrowserTurnTools(adapter: { adapter }, currentTurn: { self.turn }, wholeTasks: { true },
            launchBrowser: { launches += 1; return true }, connectionWait: .milliseconds(30))
        turn = "a"
        let first = await tools.perform("browser.open", lamp, turn: "a")
        let again = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertEqual(code(first), "not_connected")
        XCTAssertEqual(code(again), "not_connected")
        XCTAssertEqual(launches, 1)
    }

    func testStartupEndsOnStopCancelReplacementAndSwiftCancellation() async throws {
        for action in ["stop", "cancel", "replace", "swift"] {
            let (_, adapter, chrome) = await rig(connected: false)
            var launched = false
            let tools = BrowserTurnTools(adapter: { adapter }, currentTurn: { self.turn }, wholeTasks: { true },
                launchBrowser: { launched = true; return true })
            turn = "a"
            // Only the error code crosses the Task boundary; the JSON reply contains Any.
            let call = Task {
                self.code(await tools.perform("browser.open", self.lamp, turn: "a"))
            }
            for _ in 0..<100 where !launched { try await Task.sleep(for: .milliseconds(5)) }
            XCTAssertTrue(launched)
            let start = ContinuousClock.now
            switch action {
            case "stop": _ = tools.personStopped()
            case "cancel": tools.turnCancelled()
            case "replace": turn = "b"; tools.turnChanged()
            default: call.cancel()
            }
            let error = await call.value
            XCTAssertEqual(error, "cancelled", action)
            XCTAssertLessThan(start.duration(to: .now), .seconds(1), action)
            XCTAssertTrue(chrome.log.value.isEmpty)
        }
    }

    func testRefusedAddressStartsNothing() async {
        let (_, adapter, _) = await rig(connected: false)
        var launches = 0
        let refused: [[String: Any]] = [["url": "https://other.example/"], ["url": "https://blocked.example/"],
                                        ["url": "file:///private"], [:]]
        for (number, arguments) in refused.enumerated() {
            let tools = BrowserTurnTools(adapter: { adapter }, currentTurn: { self.turn }, wholeTasks: { true },
                launchBrowser: { launches += 1; return true })
            turn = "refused \(number)"
            let result = await tools.perform("browser.open", arguments, turn: turn)
            XCTAssertEqual(code(result), "not_connected")
        }
        XCTAssertEqual(launches, 0)
    }

    func testColdStartForgetsWhatStopInterruptedEarlier() async {
        let (_, adapter, chrome) = await rig(connected: false)
        var starts = false
        let tools = BrowserTurnTools(adapter: { adapter }, currentTurn: { self.turn }, wholeTasks: { true },
            launchBrowser: {
                guard starts else { return false }
                Task { await chrome.inbox.set(adapter, await adapter.attach(chrome)) }
                return true
            })
        turn = "a"
        tools.remember(request: "find a lamp", turn: "a")
        _ = await tools.perform("browser.open", lamp, turn: "a")
        _ = tools.personStopped()
        XCTAssertEqual(tools.stoppedRequest, "find a lamp")
        turn = "b"
        tools.turnChanged()
        starts = true
        let opened = await tools.perform("browser.open", lamp, turn: "b")
        XCTAssertNil(code(opened))
        XCTAssertNil(tools.stoppedRequest)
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

    /// ADR-0063: asking where the person is looking starts no task and tolerates old extensions.
    func testAttentionIsAFixedReadThatOnlyTheHostCanAskFor() async throws {
        let (_, adapter, chrome) = await rig()
        chrome.attention.mutate { $0 = ["site": .string("shop.example")] }
        let seen = try await adapter.attention(true)
        XCTAssertEqual(seen?["site"]?.stringValue, "shop.example")
        let off = try await adapter.attention(false)
        XCTAssertNil(off)
        _ = try await adapter.perform("browser.tabs", args: .object([:]), cogletID: "guest")
        XCTAssertEqual(chrome.log.value, ["browser.tabs", "browser.tabs", "browser.tabs"])
        XCTAssertEqual(chrome.sent.value.map { $0["context"]?["attention"] }, [.bool(true), .bool(false), nil])
        chrome.attention.mutate { $0 = nil }
        let old = try await adapter.attention(true)
        XCTAssertNil(old)
    }

    func testRefusesWithoutReachingChrome() async {
        let (tools, _, chrome) = await rig()
        turn = "a"
        let cases: [(String, [String: Any], String?, String)] = [
            ("browser.open", ["url": "https://elsewhere.example/"], "a", "site_not_allowed"),
            ("browser.open", lamp, "b", "cancelled"),
            ("browser.open", lamp, nil, "cancelled"),
            ("browser.commit", ["tab_id": 7], "a", "unsupported"),
            ("browser.start_download", ["url": "https://elsewhere.example/a.pdf"], "a", "site_not_allowed"),
            ("browser.cookies", ["origin": "https://elsewhere.example"], "a", "site_not_allowed"),
            ("browser.history", [:], "b", "cancelled")
        ]
        for (operation, arguments, turn, expected) in cases {
            let result = await tools.perform(operation, arguments, turn: turn)
            XCTAssertEqual(code(result), expected, operation)
        }
        XCTAssertEqual(chrome.log.value, [])
        // Blocked by the person: not something to suggest allowing.
        let blocked = await tools.perform("browser.open", ["url": "https://blocked.example/"], turn: "a")
        XCTAssertEqual(code(blocked), "site_blocked")
        XCTAssertFalse(chrome.log.value.contains("browser.open"))
    }

    func testEverySiteWorksWithoutAListUnlessBlockedOrRefusedByChrome() async {
        let (tools, _, chrome) = await rig(allowed: [], allSites: true)
        turn = "a"
        let page = await tools.perform("browser.open", ["url": "https://never-added.example/x"], turn: "a")
        XCTAssertEqual(page["title"] as? String, "Lamps")
        XCTAssertEqual(chrome.sent.value.last?["context"]?["all_sites"], .bool(true))
        let blocked = await tools.perform("browser.open", ["url": "http://www.blocked.example/"], turn: "a")
        XCTAssertEqual(code(blocked), "site_blocked")
        for (reason, expected) in [("origin not permitted in the extension", "not_permitted_in_chrome"),
                                   ("origin is blocked", "site_blocked"), ("origin not allowed", "extension_outdated")] {
            chrome.refused.mutate { $0 = ["browser.snapshot": reason] }
            let refused = await tools.perform("browser.snapshot", ["tab_id": 7, "max_nodes": 256], turn: "a")
            XCTAssertEqual(code(refused), expected)
        }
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

    func testAStoppedRequestCanRestartUntilATaskBegins() async {
        let (tools, adapter, chrome) = await rig()
        turn = "a"
        tools.remember(request: "find a lamp", turn: "a")
        _ = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertEqual(chrome.sent.value.first?["context"]?["can_restart"], .bool(true))
        XCTAssertNil(tools.stoppedRequest, "nothing was stopped")
        // The extension reports one click twice, as an event and as a kill.
        XCTAssertFalse(tools.personStopped()); XCTAssertFalse(tools.personStopped())
        await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false)
        turn = "b"
        tools.turnChanged()
        tools.remember(request: "why did you stop?", turn: "b")
        XCTAssertFalse(tools.personStopped(), "a turn that is not using Chrome goes on")
        XCTAssertEqual(tools.stoppedRequest, "find a lamp")

        // Stopped again before the restarted turn reached Chrome: end it, and keep the request.
        turn = "c"
        tools.turnChanged()
        tools.remember(request: "find a lamp", turn: "c", restarted: true)
        XCTAssertTrue(tools.personStopped())
        XCTAssertEqual(tools.stoppedRequest, "find a lamp")

        // A newer task replaces it, even when Stop arrives after that task's turn is over.
        turn = "d"
        tools.turnChanged()
        tools.remember(request: "find a rug", turn: "d")
        _ = await tools.perform("browser.open", lamp, turn: "d")
        turn = nil
        tools.turnChanged()
        XCTAssertFalse(tools.personStopped())
        XCTAssertNil(tools.stoppedRequest)
    }

    func testATurnThePersonDidNotStartCannotRestart() async {
        let (tools, _, chrome) = await rig()
        turn = "a"
        tools.remember(request: "find a lamp", turn: "earlier")
        _ = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertNil(chrome.sent.value.first?["context"]?["can_restart"])
        XCTAssertFalse(tools.personStopped())
        XCTAssertNil(tools.stoppedRequest)
    }

    func testToolbarClicksReachTheAppAndADisconnectDoesNot() async {
        let clicks = LockedBox<[BrowserToolbarClick]>([])
        let adapter = BrowserBridgeAdapter(policy: { BrowserPolicySnapshot() }, consent: Person(false),
                                           toolbarHandler: { click in clicks.mutate { $0.append(click) } })
        let generation = await adapter.attach(Extension())
        await adapter.receive(Data(#"{"type":"kill","reason":"user_toolbar_stop"}"#.utf8), generation: generation)
        await adapter.receive(Data(#"{"type":"restart"}"#.utf8), generation: generation)
        await adapter.receive(Data(#"{"type":"kill","reason":"extension_disconnected"}"#.utf8), generation: generation)
        await adapter.transportClosed(generation: generation)
        XCTAssertEqual(clicks.value, [.stop, .restart])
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

    func testEachCommitOperationSendsItsOwnStepAndAsksEveryTime() async {
        let person = Person(true)
        let (tools, _, chrome) = await rig(person: person)
        turn = "a"
        let calls: [(String, [String: Any], BrowserJSON)] = [
            ("browser.start_download", receipt,
             .object(["kind": .string("download"), "url": .string("https://shop.example/receipt.pdf")])),
            ("browser.start_download", receipt,
             .object(["kind": .string("download"), "url": .string("https://shop.example/receipt.pdf")])),
            ("browser.add_bookmark", receipt.merging(["title": "Receipt"]) { $1 },
             .object(["kind": .string("bookmark"), "url": .string("https://shop.example/receipt.pdf"), "title": .string("Receipt")])),
            ("browser.delete_cookies",
             ["tab_id": 7, "nav_seq": 1, "origin": "https://shop.example", "names": ["sid"], "summary": "Sign out"],
             .object(["kind": .string("delete_cookies"), "origin": .string("https://shop.example"), "names": .array([.string("sid")])]))
        ]
        for (index, (operation, arguments, step)) in calls.enumerated() {
            let result = await tools.perform(operation, arguments, turn: "a")
            XCTAssertNil(code(result), operation)
            let commit = chrome.sent.value.last
            XCTAssertEqual(commit?["operation"]?.stringValue, "browser.commit")
            XCTAssertEqual(commit?["args"]?["step"], step)
            let cards = await person.cards
            XCTAssertEqual(cards.count, index + 1)
            XCTAssertEqual(cards.last?.coversTask, false)
        }
    }

    func testTheRouterCannotChooseTheStep() async {
        let person = Person(true)
        let (tools, _, chrome) = await rig(person: person)
        turn = "a"
        let submit: [String: Any] = ["kind": "submit", "ref": "e1"]
        for extra in [["step": submit], ["kind": "submit"], ["ref": "e1"], ["authorization_nonce": "nonce-0123456789abcdef"]] as [[String: Any]] {
            let result = await tools.perform("browser.start_download", receipt.merging(extra) { $1 }, turn: "a")
            XCTAssertEqual(code(result), "invalid_argument", "\(extra)")
        }
        let cards = await person.cards
        XCTAssertTrue(cards.isEmpty)
        XCTAssertEqual(chrome.log.value, ["task.begin"])
    }

    func testReadingAsksOncePerTurnAndKindOfData() async {
        let person = Person(true)
        let (tools, _, _) = await rig(person: person)
        turn = "a"
        for _ in 0..<2 {
            let history = await tools.perform("browser.history", [:], turn: "a")
            XCTAssertNil(code(history))
        }
        var cards = await person.cards
        XCTAssertEqual(cards.map(\.coversTask), [true])
        let cookies = await tools.perform("browser.cookies", ["origin": "https://shop.example"], turn: "a")
        XCTAssertNil(code(cookies))
        cards = await person.cards
        XCTAssertEqual(cards.count, 2)
        turn = "b"
        tools.turnChanged()
        _ = await tools.perform("browser.history", [:], turn: "b")
        cards = await person.cards
        XCTAssertEqual(cards.count, 3, "the next turn asks again")
    }

    func testANoLastsForTheTurn() async {
        let person = Person(false)
        let (tools, _, chrome) = await rig(person: person)
        turn = "a"
        for operation in ["browser.start_download", "browser.start_download", "browser.history", "browser.history"] {
            let result = await tools.perform(operation, operation == "browser.history" ? [:] : receipt, turn: "a")
            XCTAssertEqual(code(result), "declined", operation)
        }
        var cards = await person.cards
        XCTAssertEqual(cards.count, 2, "one card for each kind of request")
        XCTAssertFalse(chrome.log.value.contains("browser.commit"))
        XCTAssertFalse(chrome.log.value.contains("browser.history"))
        turn = "b"
        tools.turnChanged()
        _ = await tools.perform("browser.start_download", receipt, turn: "b")
        cards = await person.cards
        XCTAssertEqual(cards.count, 3)
    }

    func testSaysWhatIsOffAndShowsNoCard() async {
        let person = Person(true)
        let (tools, _, chrome) = await rig(person: person)
        chrome.refused.mutate { $0 = ["browser.prepare_read": "history is turned off in the extension", "browser.commit": "native consent required"] }
        turn = "a"
        let history = await tools.perform("browser.history", [:], turn: "a")
        XCTAssertEqual(code(history), "history_off")
        let cards = await person.cards
        XCTAssertTrue(cards.isEmpty)
        let moved = await tools.perform("browser.start_download", receipt, turn: "a")
        XCTAssertEqual(code(moved), "conflict")
        for (reason, expected) in [("origin not permitted in the extension", "not_permitted_in_chrome"), ("something else", "permission_denied")] {
            chrome.refused.mutate { $0 = ["browser.prepare_commit": reason] }
            let other = await tools.perform("browser.start_download", receipt, turn: "a")
            XCTAssertEqual(code(other), expected)
        }
        let (empty, _, _) = await rig(person: person, allowed: [])
        let nothing = await empty.perform("browser.history", [:], turn: "a")
        XCTAssertEqual(code(nothing), "site_not_allowed")
    }

    func testANewTurnWithdrawsAnOpenCard() async throws {
        let person = Person(nil)
        let (tools, _, chrome) = await rig(person: person)
        turn = "a"
        let asked = Task { self.code(await tools.perform("browser.start_download", self.receipt, turn: "a")) }
        for _ in 0..<400 {
            if await !person.cards.isEmpty { break }
            try await Task.sleep(nanoseconds: 5_000_000)
        }
        turn = "b"
        tools.turnChanged()
        let answer = await asked.value
        XCTAssertEqual(answer, "cancelled")
        try await wait(for: chrome) { $0.last == "task.end" }
        XCTAssertFalse(chrome.log.value.contains("browser.commit"))
    }

    func testTheOpenTabIsUsableOnlyBeforeAnythingWasRead() async {
        let (tools, _, chrome) = await rig()
        turn = "a"
        let extra = await tools.perform("browser.use_open_tab", ["tab_id": 9], turn: "a")
        XCTAssertEqual(code(extra), "invalid_argument")
        let open = await tools.perform("browser.use_open_tab", [:], turn: "a")
        XCTAssertEqual(open["title"] as? String, "Open")
        XCTAssertEqual(open["owned"] as? Bool, false)
        for _ in 0..<2 {
            let again = await tools.perform("browser.use_open_tab", [:], turn: "a")
            XCTAssertEqual(code(again), "after_page")
        }
        XCTAssertEqual(chrome.log.value, ["task.begin", "task.join_active"])
        turn = "b"
        tools.turnChanged()
        _ = await tools.perform("browser.open", lamp, turn: "b")
        let late = await tools.perform("browser.use_open_tab", [:], turn: "b")
        XCTAssertEqual(code(late), "after_page")
        XCTAssertEqual(chrome.log.value.filter { $0 == "task.join_active" }.count, 1)
    }

    func testThePersonsTabsAreListedAndTidiedOnlyBeforeAPageWasRead() async {
        let (tools, _, chrome) = await rig()
        turn = "a"
        let close: [String: Any] = ["action": "close", "tab_ids": [4]]
        let early = await tools.perform("browser.arrange_tabs", close, turn: "a")
        XCTAssertEqual(code(early), "not_listed")
        let extra = await tools.perform("browser.list_tabs", ["query": "x"], turn: "a")
        XCTAssertEqual(code(extra), "invalid_argument")
        let list = await tools.perform("browser.list_tabs", [:], turn: "a")
        // What the site rules refuse is dropped here too.
        XCTAssertEqual((list["tabs"] as? [[String: Any]])?.compactMap { $0["tab_id"] as? Int }, [4, 6])
        let closed = await tools.perform("browser.arrange_tabs", close, turn: "a")
        XCTAssertEqual(closed["done"] as? Int, 1)
        XCTAssertEqual(chrome.sent.value.last?["args"], .object(["action": .string("close"), "tab_ids": .array([.int(4)])]))
        let unknown = await tools.perform("browser.arrange_tabs", ["action": "close", "tab_ids": [4], "force": true], turn: "a")
        XCTAssertEqual(code(unknown), "invalid_argument")
        // Titles are written by pages, so they can't lead to the page in front.
        let open = await tools.perform("browser.use_open_tab", [:], turn: "a")
        XCTAssertEqual(code(open), "after_page")
        _ = await tools.perform("browser.open", lamp, turn: "a")
        let tooLate: [(String, [String: Any])] = [
            ("browser.list_tabs", [:]), ("browser.arrange_tabs", close), ("browser.arrange_tabs", ["action": "reopen"])
        ]
        for (operation, arguments) in tooLate {
            let late = await tools.perform(operation, arguments, turn: "a")
            XCTAssertEqual(code(late), "after_page")
        }
        XCTAssertEqual(chrome.log.value, ["task.begin", "task.list_tabs", "task.arrange_tabs", "browser.open"])
        turn = "b"
        tools.turnChanged()
        let back = await tools.perform("browser.arrange_tabs", ["action": "reopen"], turn: "b")
        XCTAssertEqual(back["done"] as? Int, 1)
        let unseen = await tools.perform("browser.arrange_tabs", close, turn: "b")
        XCTAssertEqual(code(unseen), "not_listed", "reopening is not a list")
        chrome.refused.mutate { $0 = ["task.list_tabs": "tab is not part of this task"] }
        let outdated = await tools.perform("browser.list_tabs", [:], turn: "b")
        XCTAssertEqual(code(outdated), "extension_outdated")
        chrome.refused.mutate { $0 = ["browser.kept": "tab is not part of this task"] }
        let kept = await tools.perform("browser.kept", ["action": "list"], turn: "b")
        XCTAssertEqual(code(kept), "extension_outdated")
    }

    func testACancelledTurnDoesNotPrint() async throws {
        let (tools, _, chrome) = await rig()
        for cancelled in [false, true] {
            turn = "\(cancelled)"
            _ = await tools.perform("browser.open", lamp, turn: turn)
            _ = await tools.perform("browser.print", ["tab_id": 7], turn: turn)
            if cancelled { tools.turnCancelled() }
            turn = nil
            tools.turnChanged()
            try await wait(for: chrome) { $0.last == "task.end" }
            XCTAssertEqual(chrome.log.value.contains("kill"), cancelled)
            chrome.log.mutate { $0 = [] }
        }
    }

    func testAVideoAndASavedFileGoToTheExtensionAsHostOperations() async {
        let (tools, _, chrome) = await rig()
        turn = "a"
        _ = await tools.perform("browser.save_text", ["name": "Notes.md", "text": "# Notes"], turn: "a")
        _ = await tools.perform("browser.aloud", ["action": "stop"], turn: "a")
        // Neither shows anything of a page, so the tab in front may still be used.
        let front = await tools.perform("browser.use_open_tab", [:], turn: "a")
        XCTAssertNil(code(front))
        _ = await tools.perform("browser.media", ["tab_id": 7, "action": "speed", "value": 150], turn: "a")
        let path = await tools.perform("browser.save_text", ["name": "a.md", "text": "x", "path": "/tmp"], turn: "a")
        XCTAssertEqual(code(path), "invalid_argument")
        XCTAssertEqual(chrome.log.value, ["task.begin", "task.save_text", "task.aloud", "task.join_active", "task.media"])
        XCTAssertEqual(chrome.sent.value.last?["args"]?["value"], .int(150))
        // The bridge takes whole numbers only, so the planner and the extension send no others.
        let fraction = await tools.perform("browser.media", ["tab_id": 7, "action": "speed", "value": 1.5], turn: "a")
        XCTAssertEqual(code(fraction), "invalid_argument")
        _ = await tools.perform("browser.picture", ["tab_id": 7, "ref": "e4"], turn: "a")
        XCTAssertEqual(chrome.sent.value.last?["operation"], .string("task.picture"))
        _ = await tools.perform("browser.watches", ["action": "list"], turn: "a")
        XCTAssertEqual(chrome.sent.value.last?["operation"], .string("task.watches"))
        chrome.unknown.mutate { $0 = ["task.media"] }
        let outdated = await tools.perform("browser.media", ["tab_id": 7, "action": "look"], turn: "a")
        XCTAssertEqual(code(outdated), "extension_outdated")
    }

    /// ADR-0081.
    func testPasswordPaymentAndSensitivePagesArePicturedAndBlockedSitesAreNot() async {
        let adapter = BrowserBridgeAdapter(
            policy: { BrowserPolicySnapshot(allSites: true, blockedOrigins: ["https://blocked.example"],
                                            sensitiveOrigins: ["https://bank.example"]) }, consent: Person(false))
        let chrome = Extension()
        await chrome.inbox.set(adapter, await adapter.attach(chrome))
        var checks = true
        let tools = BrowserTurnTools(adapter: { adapter }, currentTurn: { self.turn }, wholeTasks: { true },
                                     checksEdits: { checks })
        turn = "a"
        // No task yet, so no picture starts one.
        let early = await tools.look(["tab_id": 3, "nav_seq": 1], turn: "a")
        XCTAssertEqual(code(early), "cancelled")
        XCTAssertEqual(chrome.log.value, [])
        _ = await tools.perform("browser.open", lamp, turn: "a")
        let seen = await tools.look(["tab_id": 3, "nav_seq": 1], turn: "a")
        XCTAssertEqual(seen["data"] as? String, "cGljdHVyZQ")
        XCTAssertEqual(Set(seen.keys), ["tab_id", "data"], "no address and no frame to keep")
        for url in ["https://shop.example/login", "https://shop.example/checkout/payment", "https://bank.example/a"] {
            chrome.seenURL.mutate { $0 = url }
            let pictured = await tools.look(["tab_id": 3, "nav_seq": 1], turn: "a")
            XCTAssertEqual(pictured["data"] as? String, "cGljdHVyZQ", url)
        }
        // Softmax may not use these at all, so the tab has left the task's reach.
        for url in ["https://blocked.example/", "chrome://settings/"] {
            chrome.seenURL.mutate { $0 = url }
            let refused = await tools.look(["tab_id": 3, "nav_seq": 1], turn: "a")
            XCTAssertEqual(code(refused), "permission_denied", url)
            XCTAssertNil(refused["data"], url)
        }
        // The extension still hears which sites are sensitive, for its rules about actions.
        XCTAssertEqual(chrome.sent.value.last?["context"]?["sensitive_origins"], .array([.string("https://bank.example")]))
        checks = false
        let before = chrome.log.value
        let off = await tools.look(["tab_id": 3, "nav_seq": 1], turn: "a")
        XCTAssertEqual(code(off), "turned_off")
        XCTAssertEqual(chrome.log.value, before)
        // An extension from before this is asked, says so, and the task goes on.
        checks = true
        chrome.unknown.mutate { $0 = ["task.look"] }
        let old = await tools.look(["tab_id": 3, "nav_seq": 1], turn: "a")
        XCTAssertEqual(code(old), "extension_outdated")
        let next = await tools.perform("browser.open", lamp, turn: "a")
        XCTAssertNil(code(next))
    }

    func testCancellingHeldPictureKeepsTheBrowserTaskAlive() async throws {
        let (tools, _, chrome) = await rig()
        turn = "a"
        _ = await tools.perform("browser.open", lamp, turn: "a")
        chrome.silent.mutate { $0 = ["task.look"] }
        let capture = Task { () -> String? in
            let answer = await tools.look(["tab_id": 3, "nav_seq": 1], turn: "a")
            XCTAssertNil(answer["data"])
            return self.code(answer)
        }
        defer { capture.cancel() }
        try await wait(for: chrome) { $0.contains("task.look") }
        let picture = try XCTUnwrap(chrome.sent.value.last)
        capture.cancel()
        let error = await capture.value
        XCTAssertEqual(error, "cancelled")
        // Use the normal closed snapshot arguments; a rejected request would not
        // demonstrate that cancellation left the task usable.
        let next = await tools.perform("browser.snapshot", ["tab_id": 7, "max_nodes": 256], turn: "a")
        XCTAssertNil(code(next))
        XCTAssertEqual(next["tab_id"] as? Int64, 7)
        let snapshot = try XCTUnwrap(chrome.sent.value.last)
        XCTAssertEqual(snapshot["operation"]?.stringValue, "browser.snapshot")
        let taskID = try XCTUnwrap(picture["context"]?["task_id"]?.stringValue)
        XCTAssertEqual(snapshot["context"]?["task_id"]?.stringValue, taskID)
        XCTAssertFalse(chrome.log.value.contains("kill"))
        XCTAssertEqual(chrome.log.value.filter { $0 == "task.begin" }.count, 1)
        XCTAssertFalse(chrome.log.value.contains("task.end"))
    }

    func testPictureRevocationDuringFinalPolicyLookup() async {
        for revoke in ["stop", "replace", "off", "none"] {
            let armed = LockedBox(false), timedOut = LockedBox(false)
            let entered = expectation(description: "final policy lookup: \(revoke)")
            let release = DispatchSemaphore(value: 0)
            let adapter = BrowserBridgeAdapter(policy: {
                var hold = false
                armed.mutate { value in hold = value; value = false }
                if hold {
                    entered.fulfill()
                    if release.wait(timeout: .now() + 5) != .success { timedOut.mutate { $0 = true } }
                }
                return BrowserPolicySnapshot(allSites: true)
            }, consent: Person(false))
            let chrome = Extension()
            await chrome.inbox.set(adapter, await adapter.attach(chrome))
            var checks = true
            let tools = BrowserTurnTools(adapter: { adapter }, currentTurn: { self.turn }, wholeTasks: { true },
                                         checksEdits: { checks })
            turn = "a"
            _ = await tools.perform("browser.open", lamp, turn: "a")
            chrome.onLook.mutate { $0 = { armed.mutate { $0 = true } } }
            let capture = Task { () -> (String?, String?) in
                let answer = await tools.look(["tab_id": 3, "nav_seq": 1], turn: "a")
                return (self.code(answer), answer["data"] as? String)
            }
            // Hold the real policy closure on the adapter actor, not a delay before capture.
            let reachedPolicy = await XCTWaiter.fulfillment(of: [entered], timeout: 3)
            XCTAssertEqual(reachedPolicy, .completed)
            switch revoke {
            case "stop": tools.turnCancelled()
            case "replace": turn = "b"; tools.turnChanged()
            case "off": checks = false
            default: break
            }
            release.signal()
            let (error, data) = await capture.value
            XCTAssertFalse(timedOut.value, revoke)
            if revoke == "none" {
                XCTAssertNil(error)
                XCTAssertEqual(data, "cGljdHVyZQ")
            } else {
                XCTAssertEqual(error, "cancelled", revoke)
                XCTAssertNil(data, revoke)
            }
        }
    }

    func testAFollowUpNamesOnlyThisAppsFinishedTasks() async {
        let (tools, _, chrome) = await rig()
        turn = "a"
        let nothing = await tools.perform("browser.continue_tab", [:], turn: "a")
        XCTAssertEqual(code(nothing), "not_found")
        XCTAssertEqual(chrome.log.value, [])
        var finished: [BrowserJSON] = []
        for index in 0..<10 {
            turn = "t\(index)"
            tools.turnChanged()
            _ = await tools.perform("browser.open", lamp, turn: turn)
            if let id = chrome.sent.value.last?["context"]?["task_id"] { finished.append(id) }
        }
        turn = "b"
        tools.turnChanged()
        let page = await tools.perform("browser.continue_tab", ["tab_id": 3], turn: "b")
        XCTAssertEqual(page["title"] as? String, "Open")
        let sent = chrome.sent.value.last
        XCTAssertEqual(sent?["operation"]?.stringValue, "task.join_earlier")
        XCTAssertEqual(sent?["args"], .object(["tasks": .array(Array(finished.suffix(8))), "tab_id": .int(3)]))
        // A page has been read by now, so the person's own tabs are out.
        _ = await tools.perform("browser.continue_tab", [:], turn: "b")
        XCTAssertEqual(chrome.sent.value.last?["args"],
                       .object(["tasks": .array(Array(finished.suffix(8))), "opened_only": .bool(true)]))
        for bad in [["tab_id": -1], ["tab_id": "3"], ["tasks": ["x"]]] as [[String: Any]] {
            let refused = await tools.perform("browser.continue_tab", bad, turn: "b")
            XCTAssertEqual(code(refused), "invalid_argument", "\(bad)")
        }
    }

    func testSaysWhyATabCannotBeUsed() async {
        for (allSites, reason, expected) in [(true, "disallowed URL", "not_a_web_page"), (true, "origin is blocked", "site_blocked"),
                                             (true, "origin not permitted in the extension", "not_permitted_in_chrome"),
                                             (false, "origin not allowed", "site_not_allowed")] {
            let (tools, _, chrome) = await rig(allSites: allSites)
            chrome.refused.mutate { $0 = ["task.join_active": reason] }
            turn = "a"
            let refused = await tools.perform("browser.use_open_tab", [:], turn: "a")
            XCTAssertEqual(code(refused), expected)
        }
        // Chrome's store opens, but no extension can read it.
        let (opener, _, store) = await rig()
        store.refused.mutate { $0 = ["browser.open": "disallowed URL"] }
        let sealed = await opener.perform("browser.open", lamp, turn: "a")
        XCTAssertEqual(code(sealed), "not_a_web_page")
        let (tools, _, chrome) = await rig()
        chrome.oldJoin.mutate { $0 = true }
        let outdated = await tools.perform("browser.use_open_tab", [:], turn: "a")
        XCTAssertEqual(code(outdated), "extension_outdated")
        // Nor does a page from a site outside the rules get through.
        let (strict, _, _) = await rig(allowed: ["https://other.example"])
        let outside = await strict.perform("browser.use_open_tab", [:], turn: "a")
        XCTAssertNotNil(code(outside))
    }

    func testPressingAButtonAsksEachTime() async {
        let person = Person(true)
        let (tools, _, chrome) = await rig(person: person)
        turn = "a"
        let button: [String: Any] = ["tab_id": 7, "nav_seq": 1, "ref": "e4", "summary": "Send the message to Ann"]
        for count in 1...2 {
            let pressed = await tools.perform("browser.press", button, turn: "a")
            XCTAssertNil(code(pressed))
            let cards = await person.cards
            XCTAssertEqual(cards.count, count)
            XCTAssertEqual(cards.last?.summary, "Send the message to Ann")
        }
        let commit = chrome.sent.value.last { $0["operation"]?.stringValue == "browser.commit" }
        XCTAssertEqual(commit?["args"]?["step"], .object(["kind": .string("click"), "ref": .string("e4")]))
        // The router can't choose another kind of step.
        let other = button.merging(["step": ["kind": "upload", "ref": "e4", "path": "/etc/passwd"]]) { $1 }
        let refused = await tools.perform("browser.press", other, turn: "a")
        XCTAssertEqual(code(refused), "invalid_argument")
        let task = await tools.perform(BrowserTurnTools.task, ["task": "x"], turn: "a")
        XCTAssertEqual(code(task), "unsupported")
        // Turning the setting off counts at once, before the router hears of it.
        wholeTasks = false
        let off = await tools.perform("browser.press", button, turn: "a")
        XCTAssertEqual(code(off), "press_off")
        let cards = await person.cards
        XCTAssertEqual(cards.count, 2)
    }

    func testEachDisabledReasonIsClosedAndNotAnEnableOperation() async {
        for (reason, expected) in [
            ("Softmax is turned off in the extension", "extension_off"),
            ("bookmarks is turned off in the extension", "bookmarks_off"),
            ("history is turned off in the extension", "history_off"),
            ("cookies is turned off in the extension", "cookies_off"),
            ("adding scripts is turned off in the extension", "scripts_off"),
            ("unknown setting is turned off in the extension", "turned_off"),
            ("origin not permitted in the extension", "not_permitted_in_chrome"),
            ("something unknown", "permission_denied")
        ] {
            let (tools, _, chrome) = await rig()
            turn = "a"
            chrome.refused.mutate { $0 = ["task.begin": reason] }
            let result = await tools.perform("browser.use_open_tab", [:], turn: "a")
            XCTAssertEqual(code(result), expected, reason)
            XCTAssertEqual(Set(result.keys), ["error"], "raw extension text never reaches the reply")
            let unsupported = await tools.perform("host.enable_extension", [:], turn: "a")
            XCTAssertEqual(code(unsupported), "unsupported")
            XCTAssertEqual(chrome.log.value, ["task.begin"])
        }
    }

    func testTheSwitchedOffExtensionKeepsItsReasonAndTellsThePerson() async {
        let (_, adapter, chrome) = await rig()
        var told: [(BlockedNotice, String)] = []
        let tools = BrowserTurnTools(adapter: { adapter }, currentTurn: { self.turn }, wholeTasks: { true },
            blocked: { told.append(($0, $1)) })
        chrome.refused.mutate { $0 = ["task.begin": "Softmax is turned off in the extension"] }
        turn = "a"
        let joined = await tools.perform("browser.use_open_tab", [:], turn: "a")
        XCTAssertEqual(code(joined), "extension_off")
        XCTAssertEqual(told.map(\.0), [.extensionOff])
        XCTAssertEqual(told.map(\.1), ["a"])
        XCTAssertEqual(chrome.log.value, ["task.begin"], "no enable operation or retry")
        chrome.refused.mutate { $0 = ["browser.prepare_read": "history is turned off in the extension"] }
        turn = "b"
        tools.turnChanged()
        let history = await tools.perform("browser.history", [:], turn: "b")
        XCTAssertEqual(code(history), "history_off")
        XCTAssertEqual(told.count, 1)
    }

    func testAScriptShowsItsCodeEachTimeAndRunsOnlyAfterAYes() async {
        let person = Person(true)
        let (tools, adapter, chrome) = await rig(person: person)
        turn = "a"
        let code = "// Sorts the list.\nreturn 5 + ' rows';"
        let script: [String: Any] = ["tab_id": 7, "nav_seq": 1, "code": code, "summary": "Add a sort button"]
        for count in 1...2 {
            let ran = await tools.perform("browser.add_script", script, turn: "a")
            let answer = ran["script"] as? [String: Any]
            XCTAssertEqual(answer?["ok"] as? Bool, true)
            XCTAssertEqual(answer?["text"] as? String, "5 rows")
            XCTAssertEqual(answer?.count, 2)
            XCTAssertNil(ran["extra"])
            let cards = await person.cards
            XCTAssertEqual(cards.count, count)
            XCTAssertEqual(cards.last?.script, code)
            XCTAssertEqual(cards.last?.coversTask, false)
        }
        let step = BrowserJSON.object(["kind": .string("script"), "code": .string(code)])
        XCTAssertEqual(chrome.sent.value.last?["args"]?["step"], step)
        // Nobody is asked about code that the card can't show as it is, or about another step.
        for (key, value) in [("code", "a\u{202e}b"), ("code", "a\u{200b}b"), ("code", "let \u{3164} = 1"),
                             ("code", "let row\u{200d}s = 1"), ("code", "let row\u{fe0f}s = 1"), ("code", "let \u{2139}\u{fe0f} = 1"), ("code", "'\u{2764}\u{fe0f}\u{fe0f}'"),
                             ("code", "1" + String(repeating: "\n", count: 12) + "2"), ("summary", "Sorts\nit"), ("summary", "a\u{202e}b"), ("code", " \n"), ("code", String(repeating: "x", count: 16_385)),
                             ("summary", " "), ("step", "x"), ("authorization_nonce", "nonce-0123456789abcdef")] {
            let refused = await tools.perform("browser.add_script", script.merging([key: value]) { $1 }, turn: "a")
            XCTAssertEqual(self.code(refused), "invalid_argument", key)
        }
        // A guest's commit never carries one.
        do {
            _ = try await adapter.perform("browser.commit", args: .object(["tab_id": .int(7), "nav_seq": .int(1), "step": step, "summary": .string("x")]), cogletID: "guest")
            XCTFail("a guest sent a script")
        } catch {}
        var cards = await person.cards
        XCTAssertEqual(cards.count, 2)
        // An emoji shows, so it may stay.
        let heart = await tools.perform("browser.add_script", script.merging(["code": "return '\u{2764}\u{fe0f}'"]) { $1 }, turn: "a")
        XCTAssertNil(self.code(heart))
        // An extension from before scripts would refuse only after the card.
        chrome.oldScripts.mutate { $0 = true }
        let old = await tools.perform("browser.add_script", script, turn: "a")
        XCTAssertEqual(self.code(old), "extension_outdated")
        chrome.oldScripts.mutate { $0 = false }
        cards = await person.cards
        XCTAssertEqual(cards.count, 3)
        chrome.refused.mutate { $0 = ["browser.prepare_commit": "adding scripts is turned off in the extension"] }
        let off = await tools.perform("browser.add_script", script, turn: "a")
        XCTAssertEqual(self.code(off), "scripts_off")
        cards = await person.cards
        XCTAssertEqual(cards.count, 3)
    }

    func testARefusedScriptIsNotAskedForAgain() async {
        let person = Person(false)
        let (tools, _, chrome) = await rig(person: person)
        turn = "a"
        for _ in 0..<2 {
            let result = await tools.perform("browser.add_script", ["tab_id": 7, "nav_seq": 1, "code": "1", "summary": "x"], turn: "a")
            XCTAssertEqual(code(result), "declined")
        }
        let cards = await person.cards
        XCTAssertEqual(cards.count, 1)
        XCTAssertFalse(chrome.log.value.contains("browser.commit"))
    }

    func testAnExtensionThatCannotQueryIsOutdated() async {
        let (tools, _, chrome) = await rig()
        turn = "a"
        _ = await tools.perform("browser.open", lamp, turn: "a")
        let query: [String: Any] = ["tab_id": 7, "xpath": "//a", "max_nodes": 50]
        let answer = await tools.perform("browser.query", query, turn: "a")
        XCTAssertEqual(answer["tab_id"] as? Int, 7)
        chrome.unknown.mutate { $0 = ["browser.query"] }
        let old = await tools.perform("browser.query", query, turn: "a")
        XCTAssertEqual(code(old), "extension_outdated")
    }

    /// The extension shows the card, so the app neither asks nor learns which file it was.
    func testAFileIsChosenOnTheExtensionsCard() async throws {
        let person = Person(true)
        let (tools, _, chrome) = await rig(person: person, timeoutNs: 500_000_000, fileCardNs: 10_000_000_000)
        turn = "a"
        let file: [String: Any] = ["tab_id": 7, "nav_seq": 1, "ref": "e4", "summary": "Your CV"]
        let given = await tools.perform("browser.attach_file", file, turn: "a")
        XCTAssertEqual(given["tab_id"] as? Int, 7)
        XCTAssertEqual(chrome.log.value, ["task.begin", "task.attach_file"])
        let cards = await person.cards
        XCTAssertTrue(cards.isEmpty)
        let named = await tools.perform("browser.attach_file", file.merging(["path": "/etc/passwd"]) { $1 }, turn: "a")
        XCTAssertEqual(code(named), "invalid_argument")

        // It may take the person longer than any other request may take.
        chrome.silent.mutate { $0 = ["task.attach_file"] }
        let waiting = Task { self.code(await tools.perform("browser.attach_file", file, turn: "a")) }
        try await Task.sleep(nanoseconds: 900_000_000)
        XCTAssertFalse(chrome.log.value.contains("kill"))
        turn = nil
        tools.turnChanged()
        let ended = await waiting.value
        XCTAssertEqual(ended, "cancelled")

        turn = "b"
        tools.turnChanged()
        chrome.silent.mutate { $0 = [] }
        chrome.refused.mutate { $0 = ["task.attach_file": "the person declined to give a file"] }
        let declined = await tools.perform("browser.attach_file", file, turn: "b")
        XCTAssertEqual(code(declined), "declined")
    }

    func testBlockingASiteEndsTheWaitForAFile() async throws {
        let (tools, _, chrome) = await rig()
        turn = "a"
        chrome.silent.mutate { $0 = ["task.attach_file"] }
        let waiting = Task { self.code(await tools.perform("browser.attach_file",
            ["tab_id": 7, "nav_seq": 1, "ref": "e4", "summary": "Your CV"], turn: "a")) }
        try await wait(for: chrome) { $0.last == "task.attach_file" }
        blocked.mutate { $0.append("https://shop.example") }
        let ended = await waiting.value
        XCTAssertEqual(ended, "cancelled")
        try await wait(for: chrome) { $0.contains("kill") }
    }

    func testLocalPageEditUsesJoinedTabAndRealResult() async {
        for changed: Int64 in [0, 1] {
            let (tools, _, chrome) = await rig()
            chrome.editChanged.mutate { $0 = changed }
            turn = "local"
            let edit: [String: Any] = ["kind": "look", "look": "dark"]
            let result = await tools.pageEdit(edit, turn: "local", eligible: { true })
            XCTAssertEqual(result, changed == 1 ? "changed" : "unchanged")
            XCTAssertEqual(chrome.log.value, ["task.begin", "task.join_active", "browser.edit"])
            XCTAssertEqual(chrome.sent.value.last?["args"], .object([
                "tab_id": .int(3), "nav_seq": .int(1),
                "edits": .array([.object(["kind": .string("look"), "look": .string("dark")])])]))
            turn = nil; tools.turnChanged()
        }
    }

    func testLocalPageEditRefusalLostContextAndMalformedResultNeverRetry() async {
        for variant in 0..<4 {
            let (tools, _, chrome) = await rig()
            turn = "local"
            if variant == 0 { chrome.oldJoin.mutate { $0 = true } }
            if variant == 1 { chrome.refused.mutate { $0 = ["task.join_active": "origin is blocked"] } }
            if variant == 3 { chrome.badBatch.mutate { $0 = true } }
            var checks = 0
            let result = await tools.pageEdit(["kind": "undo", "steps": 1], turn: "local", eligible: {
                checks += 1
                return variant != 2 || checks == 1
            })
            XCTAssertNotEqual(result, "changed")
            XCTAssertEqual(chrome.log.value.filter { $0 == "browser.edit" }.count, variant == 3 ? 1 : 0)
            turn = nil; tools.turnChanged()
        }
    }

    private let click: [String: Any] = ["kind": "click", "ref": "e1"]

    func testNamedActionSendsOneBatchAndNeverRepeatsIt() async {
        let done: [String: BrowserJSON] = ["tab_id": .int(3), "nav_seq": .int(1), "completed": .int(1), "stop": .string("done")]
        let failed: [String: BrowserJSON] = ["tab_id": .int(3), "nav_seq": .int(1), "completed": .int(0), "stop": .string("error")]
        let moved = done.merging(["nav_seq": .int(2), "stop": .string("navigated")]) { $1 }
        for (ends, expected) in [(done, "returned"), (moved, "returned"), (failed, "uncertain"), ([:], "uncertain")] {
            let (tools, _, chrome) = await rig()
            chrome.batch.mutate { $0 = ends }
            turn = "local"
            let result = await tools.pageAction(named: "Details", turn: "local", eligible: { true }, plan: { _ in [self.click] })
            XCTAssertEqual(result, expected)
            XCTAssertEqual(chrome.log.value, ["task.begin", "task.join_active", "browser.batch"])
            turn = nil; tools.turnChanged()
        }
    }

    func testNamedActionConfirmsStateOrSaysUncertain() async {
        for (shown, expected) in [(true, "changed"), (false, "uncertain")] {
            let (tools, _, chrome) = await rig()
            chrome.batch.mutate { $0 = ["tab_id": .int(3), "nav_seq": .int(1), "completed": .int(1),
                                        "stop": .string("done"), "snapshot": .object([:])] }
            turn = "local"
            let result = await tools.pageAction(named: "News", turn: "local", eligible: { true },
                plan: { _ in [["kind": "check", "ref": "e2"]] }, confirms: { _, _ in shown })
            XCTAssertEqual(result, expected)
            XCTAssertEqual(chrome.log.value.filter { $0 == "browser.batch" }.count, 1)
            turn = nil; tools.turnChanged()
        }
    }

    func testNamedActionSendsNoInputWhenUnsureStoppedOrMoved() async {
        for variant in 0..<5 {
            let (tools, _, chrome) = await rig()
            turn = "local"
            if variant == 1 { chrome.refused.mutate { $0 = ["task.join_active": "origin is blocked"] } }
            var eligible = true
            let result = await tools.pageAction(named: "Details", turn: "local", eligible: { eligible }, plan: { _ in
                if variant == 2 { eligible = false }
                if variant == 3 { self.turn = "next"; tools.turnChanged() }
                if variant == 4 { return [] }
                return variant == 0 ? nil : [self.click]
            })
            // Variants 2 and 3 lose the context between the plan and the batch.
            XCTAssertEqual(result, ["hand_over", "hand_over", "cancelled", "cancelled", "unchanged"][variant])
            XCTAssertFalse(chrome.log.value.contains("browser.batch"))
            turn = nil; tools.turnChanged()
        }
    }

    func testLocalScrollUsesJoinedTabAndNavigationExactlyOnce() async {
        let (tools, _, chrome) = await rig()
        turn = "local"
        let result = await tools.scroll(dy: -600, turn: "local", eligible: { true })
        XCTAssertEqual(result, "returned", "return is not a claim of visible change")
        XCTAssertEqual(chrome.log.value, ["task.begin", "task.join_active", "browser.batch"])
        XCTAssertEqual(chrome.sent.value.last?["args"], .object([
            "tab_id": .int(3), "nav_seq": .int(1),
            "steps": .array([.object(["kind": .string("scroll"), "dy_px": .int(-600)])])]))
        turn = nil; tools.turnChanged()
    }

    func testLocalScrollRefusalOldJoinAndLostContextNeverDispatchBatch() async {
        for variant in 0..<3 {
            let (tools, _, chrome) = await rig()
            turn = "local"
            if variant == 0 { chrome.oldJoin.mutate { $0 = true } }
            if variant == 1 { chrome.refused.mutate { $0 = ["task.join_active": "origin is blocked"] } }
            var checks = 0
            let result = await tools.scroll(dy: 600, turn: "local", eligible: {
                checks += 1
                return variant != 2 || checks == 1
            })
            XCTAssertNotEqual(result, "returned")
            XCTAssertFalse(chrome.log.value.contains("browser.batch"))
            turn = nil; tools.turnChanged()
        }
    }

    func testLocalScrollMalformedBatchIsUncertainAndNotRetried() async {
        let (tools, _, chrome) = await rig()
        chrome.badBatch.mutate { $0 = true }
        turn = "local"
        let result = await tools.scroll(dy: 600, turn: "local", eligible: { true })
        XCTAssertEqual(result, "uncertain")
        XCTAssertEqual(chrome.log.value.filter { $0 == "browser.batch" }.count, 1)
        turn = nil; tools.turnChanged()
    }

    func testLocalScrollStopAtEachAwaitNeverRepeatsAndRecovers() async throws {
        for held in ["task.begin", "task.join_active", "browser.batch"] {
            let (tools, adapter, chrome) = await rig()
            turn = "old"
            chrome.silent.mutate { $0 = [held] }
            let old = Task { await tools.scroll(dy: 600, turn: "old", eligible: { true }) }
            try await wait(for: chrome) { $0.contains(held) }
            tools.turnCancelled(); turn = "new"; tools.turnChanged()
            let result = await old.value
            XCTAssertNotEqual(result, "returned")
            chrome.silent.mutate { $0 = [] }
            _ = await tools.perform("browser.open", lamp, turn: "new")
            XCTAssertEqual(chrome.log.value.filter { $0 == "browser.batch" }.count, held == "browser.batch" ? 1 : 0)
            XCTAssertEqual(chrome.log.value.filter { $0 == "task.end" }.count, 1)
            XCTAssertEqual(turn, "new")
            await adapter.kill(reason: "runtime_kill", emitEvent: false)
            turn = nil; tools.turnChanged()
        }
    }

    func testLocalScrollTimeoutAndTransportReplacementNeverReplay() async throws {
        for replace in [false, true] {
            let (tools, adapter, chrome) = await rig(timeoutNs: 30_000_000)
            turn = "local"
            chrome.silent.mutate { $0 = ["browser.batch"] }
            let run = Task { await tools.scroll(dy: 600, turn: "local", eligible: { true }) }
            try await wait(for: chrome) { $0.contains("browser.batch") }
            if replace { _ = await adapter.attach(Extension()) }
            let result = await run.value
            XCTAssertNotEqual(result, "returned")
            XCTAssertEqual(chrome.log.value.filter { $0 == "browser.batch" }.count, 1)
            turn = nil; tools.turnChanged()
        }
    }

    func testLocalScrollWaitsForHeldPredecessorEnd() async throws {
        let (tools, _, chrome) = await rig(timeoutNs: 80_000_000)
        turn = "old"
        _ = await tools.perform("browser.open", lamp, turn: "old")
        chrome.silent.mutate { $0 = ["task.end"] }
        turn = "local"; tools.turnChanged()
        try await wait(for: chrome) { $0.contains("task.end") }
        let local = Task { await tools.scroll(dy: 600, turn: "local", eligible: { true }) }
        await Task.yield()
        XCTAssertEqual(chrome.log.value.filter { $0 == "task.begin" }.count, 1)
        tools.turnCancelled(); turn = nil; tools.turnChanged()
        let result = await local.value
        XCTAssertNotEqual(result, "returned")
        XCTAssertFalse(chrome.log.value.contains("browser.batch"))
    }

    func testCatalogOffersNoCommit() {
        let names = BrowserTurnTools.catalog(wholeTasks: false).compactMap { $0["name"] as? String }
        XCTAssertEqual(names, [
            "browser.add_bookmark", "browser.add_script", "browser.aloud", "browser.arrange_tabs", "browser.attach_file", "browser.batch", "browser.bookmarks", "browser.close", "browser.continue_tab", "browser.cookies",
            "browser.delete_cookies", "browser.downloads", "browser.edit", "browser.extract", "browser.history", "browser.keep", "browser.kept", "browser.list_tabs",
            "browser.load_more", "browser.media", "browser.open", "browser.picture", "browser.print", "browser.query", "browser.save_text", "browser.snapshot", "browser.start_download", "browser.use_open_tab",
            "browser.watch", "browser.watches"
        ])
        let whole = BrowserTurnTools.catalog(wholeTasks: true).compactMap { $0["name"] as? String }
        XCTAssertEqual(Set(whole), Set(names).union(["browser.press", "browser.task"]))
    }
}

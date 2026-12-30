import AppKit
import CogletTypes
import SoftmaxAppSurface
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor
final class InspectionSpy: ConsoleInspectionProvider {
    var queries: [String] = []
    var shouldThrow = false
    struct Boom: Error {}
    func patchHistory(address: String) async throws -> [ConsolePatchRecord] { [] }
    func queryMemories(address: String, query: String) async throws -> [ConsoleMemoryRecord] {
        queries.append(query)
        if shouldThrow { throw Boom() }
        return [ConsoleMemoryRecord(id: "m1", summary: "s", content: "<b>x</b>")]
    }
}

final class SoftmaxStatusMenuTests: XCTestCase {
    @MainActor
    func testStatusItemAutosavesAndSeedsFirstRunPosition() throws {
        try withPositionDefaults { defaults in
            let owner = makeStatusMenu(testing: false, defaults: defaults)
            defer { owner.removeSnapshotStatusItem() }
            XCTAssertEqual(owner.statusItem.autosaveName, "SoftmaxStatus")
            XCTAssertTrue(owner.statusItem.isVisible)
            XCTAssertEqual(defaults.object(forKey: "NSStatusItem Preferred Position SoftmaxStatus") as? Int, 0)
        }
    }

    @MainActor
    func testStatusItemPreservesUserSavedPosition() throws {
        try withPositionDefaults { defaults in
            let key = "NSStatusItem Preferred Position SoftmaxStatus"
            defaults.set(420, forKey: key)
            let owner = makeStatusMenu(testing: false, defaults: defaults)
            defer { owner.removeSnapshotStatusItem() }
            XCTAssertEqual(defaults.object(forKey: key) as? Int, 420)
        }
    }

    @MainActor
    func testTestingStatusItemDoesNotMutatePositionDefaults() throws {
        try withPositionDefaults { defaults in
            let key = "NSStatusItem Preferred Position SoftmaxStatus"
            for position in [nil, 420] as [Int?] {
                defaults.set(position, forKey: key)
                let before = comparableDefaults(defaults)
                let owner = makeStatusMenu(testing: true, defaults: defaults)
                XCTAssertEqual(owner.statusItem.autosaveName, "SoftmaxStatus")
                XCTAssertEqual(comparableDefaults(defaults), before)
                owner.removeSnapshotStatusItem()
                XCTAssertEqual(comparableDefaults(defaults), before)
            }
        }
    }

    // macOS writes its linguistic-asset bookkeeping to the global domain at any time.
    private func comparableDefaults(_ defaults: UserDefaults) -> NSDictionary {
        defaults.dictionaryRepresentation()
            .filter { !$0.key.hasPrefix("NSLinguisticDataAssets") } as NSDictionary
    }

    @MainActor
    private func makeStatusMenu(testing: Bool, defaults: UserDefaults) -> SoftmaxStatusMenu {
        SoftmaxStatusMenu(model: ShellModel(testing: testing), summonCoglet: {},
            settings: {}, about: {}, quit: {}, searchCommands: {}, dismissOverlay: {}, defaults: defaults)
    }

    @MainActor
    private func withPositionDefaults(_ test: (UserDefaults) -> Void) throws {
        let suite = "SoftmaxStatusMenuTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        test(defaults)
    }


    @MainActor
    func testReopenSummonsOnlyWhenNoWindowsAreVisibleOutsideTesting() {
        for testing in [false, true] {
            let delegate = AppDelegate(model: ShellModel(testing: testing))
            var summons = 0
            delegate.summonCoglet = { summons += 1 }
            for hasVisibleWindows in [true, false] {
                XCTAssertTrue(delegate.applicationShouldHandleReopen(NSApplication.shared,
                    hasVisibleWindows: hasVisibleWindows))
                XCTAssertEqual(summons, !testing && !hasVisibleWindows ? 1 : 0,
                    "testing=\(testing), hasVisibleWindows=\(hasVisibleWindows)")
            }
        }
    }

    @MainActor
    func testHealthyMenuContainsOnlyCoreActions() throws {
        try withStatusMenu(searchCommands: {}) { owner, menu, model in
            model.permissions = .init(microphone: .granted, inputMonitoring: .granted)
            owner.menuNeedsUpdate(menu)
            XCTAssertEqual(menu.items.map { $0.identifier?.rawValue }, [
                "menu.summon_coglet", "menu.type_to_babybear", "menu.separator.menu.commands",
                "menu.commands", "menu.console", "menu.settings", "menu.about", "menu.separator.menu.quit", "menu.quit"
            ])
            XCTAssertEqual(menu.items.filter { !$0.isSeparatorItem }.map(\.title),
                ["Show Babybear", "Type to Babybear", "Commands…", "Console…", "Settings…", "About Softmax", "Quit Softmax"])
            XCTAssertTrue(menu.items.filter { !$0.isSeparatorItem }.allSatisfy(\.isEnabled))
            XCTAssertFalse(menu.items.contains { $0.identifier?.rawValue.hasPrefix("menu.info.") == true })
            owner.menuWillOpen(menu)
            XCTAssertEqual(model.appControls.registrationInventory().filter { $0.window == "menu_bar" }.count, 7)
        }
    }

    @MainActor
    func testRejectedCredentialStaysInBrowserWorkStatusAfterRetirement() {
        let owner = BrowserWorkSettingsOwner(shell: ShellModel(testing: true), session: RealtimeVoiceSession(
            manager: RealtimeSessionManager(preferred: .text, tokens: BrowserPreviewTokens())))
        owner.startFinished(.refused, route: "openai", epoch: UUID())
        XCTAssertFalse(owner.status.contains("credential_rejected"))
        owner.startFinished(.credentialRejected, route: "openai", epoch: UUID())
        XCTAssertTrue(owner.status.contains("credential_rejected: the openai provider"), owner.status)
        owner.retire()
        XCTAssertTrue(owner.status.contains("credential_rejected"), owner.status)
    }

    @MainActor
    func testConsoleSnapshotBuilderProducesValidJSONWithoutInitializingLazySubsystems() throws {
        let model = ShellModel(testing: true)
        XCTAssertFalse(model.browserBridgeActive)
        let jsonText = try XCTUnwrap(ConsoleSnapshotBuilder.jsonString(model: model))
        XCTAssertFalse(model.browserBridgeActive)
        XCTAssertFalse(model.browserServiceCreated, "Console snapshot must not lazily instantiate BrowserBridgeService")
        let obj = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(jsonText.utf8)) as? [String: Any])
        XCTAssertEqual(obj["brand"] as? String, "Softmax")
        XCTAssertEqual(obj["scope"] as? String, "softmax-mac")
        XCTAssertEqual(obj["queryBinding"] as? String, "softmax-mac/0")
        XCTAssertNotNil(obj["root"] as? [String: Any])
        XCTAssertNotNil(obj["externals"] as? [[String: Any]])
        XCTAssertNotNil(obj["substrates"] as? [[String: Any]])
        XCTAssertNotNil(obj["edges"] as? [[String: Any]])
    }

    @MainActor
    func testConsoleSnapshotShowsBrowserBridgeIdleWithoutAConnection() throws {
        let model = ShellModel(testing: true)
        XCTAssertNil(model.browserService.connectedBrowser)
        XCTAssertTrue(model.browserServiceCreated)
        XCTAssertFalse(model.browserBridgeActive)
        let jsonText = try XCTUnwrap(ConsoleSnapshotBuilder.jsonString(model: model))
        let obj = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(jsonText.utf8)) as? [String: Any])
        var nodes = [try XCTUnwrap(obj["root"] as? [String: Any])]
        var browser: [String: Any]?
        while let node = nodes.popLast() {
            if node["id"] as? String == "surface.browser" { browser = node }
            nodes += node["children"] as? [[String: Any]] ?? []
        }
        let node = try XCTUnwrap(browser)
        XCTAssertEqual(node["status"] as? String, "idle")
        XCTAssertEqual(node["subtitle"] as? String, "off")
    }

    // MARK: Console operator bridge (Send Event / Join LLM Session)

    private let operatorAuthority = ConsoleOperatorAuthority(nodes: [
        "Softmax.Runtime.Worker": .init(eventTypes: ["task.run"], sessionIDs: ["s-1"]),
    ])

    private func parsed(_ body: Any) -> Result<ConsoleOperatorCommand, ConsoleOperatorFailure> {
        ConsoleOperatorBridge.parse(body, authority: operatorAuthority)
    }

    func testOperatorBridgeAcceptsDeclaredSendEventAndJoin() {
        XCTAssertEqual(parsed(["kind": "sendEvent", "address": "Softmax.Runtime.Worker", "eventType": "task.run",
                               "payload": ["n": 1, "ok": true, "s": "x", "l": [NSNull()]] as [String: Any]]),
            .success(.sendEvent(address: "Softmax.Runtime.Worker", eventType: "task.run",
                payload: .object(["n": .number(1), "ok": .bool(true), "s": .string("x"), "l": .array([.null])]))))
        XCTAssertEqual(parsed(["kind": "joinSession", "address": "Softmax.Runtime.Worker", "sessionId": "s-1"]),
            .success(.joinSession(address: "Softmax.Runtime.Worker", sessionID: "s-1")))
    }

    func testOperatorBridgeRejectsUnknownNodeEventSessionAndExtraKeys() {
        let send: [String: Any] = ["kind": "sendEvent", "address": "Softmax.Runtime.Worker", "eventType": "task.run", "payload": [:] as [String: Any]]
        var other = send; other["address"] = "Softmax.Runtime.Other"
        XCTAssertEqual(parsed(other), .failure(.unauthorized))
        other = send; other["eventType"] = "task.delete"
        XCTAssertEqual(parsed(other), .failure(.unauthorized))
        other = send; other["extra"] = 1
        XCTAssertEqual(parsed(other), .failure(.malformed))
        XCTAssertEqual(parsed(["kind": "joinSession", "address": "Softmax.Runtime.Worker", "sessionId": "s-2"]), .failure(.unauthorized))
        XCTAssertEqual(parsed(["kind": "nope", "address": "Softmax.Runtime.Worker"]), .failure(.malformed))
        XCTAssertEqual(parsed("string"), .failure(.malformed))
        XCTAssertEqual(ConsoleOperatorBridge.parse(send, authority: .none), .failure(.unauthorized))
    }

    func testOperatorBridgeBoundsPayloadDepthAndSize() {
        var deep: Any = 1
        for _ in 0...ConsoleOperatorLimits.maxPayloadDepth + 1 { deep = [deep] }
        XCTAssertNil(ConsoleOperatorBridge.sanitize(deep))
        XCTAssertNil(ConsoleOperatorBridge.sanitize(String(repeating: "a", count: ConsoleOperatorLimits.maxPayloadStringLength + 1)))
        XCTAssertNil(ConsoleOperatorBridge.sanitize(Array(repeating: 0, count: ConsoleOperatorLimits.maxPayloadNodes + 1)))
        XCTAssertNil(ConsoleOperatorBridge.sanitize(Date()))
        XCTAssertEqual(parsed(["kind": "sendEvent", "address": "Softmax.Runtime.Worker", "eventType": "task.run",
                               "payload": deep]), .failure(.malformed))
    }

    @MainActor
    func testOperatorBridgeHandleFailsClosedWithoutDispatcherAndMapsErrorsGenerically() async {
        final class Spy: ConsoleOperatorDispatcher {
            var commands: [ConsoleOperatorCommand] = []
            var shouldThrow = false
            struct Boom: Error {}
            func perform(_ command: ConsoleOperatorCommand) async throws {
                commands.append(command)
                if shouldThrow { throw Boom() }
            }
        }
        let body: [String: Any] = ["kind": "joinSession", "address": "Softmax.Runtime.Worker", "sessionId": "s-1"]
        let none = await ConsoleOperatorBridge.handle(body: body, authority: operatorAuthority, dispatcher: nil)
        XCTAssertEqual(none, .unavailable)
        let spy = Spy()
        let ok = await ConsoleOperatorBridge.handle(body: body, authority: operatorAuthority, dispatcher: spy)
        XCTAssertNil(ok)
        XCTAssertEqual(spy.commands, [.joinSession(address: "Softmax.Runtime.Worker", sessionID: "s-1")])
        spy.shouldThrow = true
        let failed = await ConsoleOperatorBridge.handle(body: body, authority: operatorAuthority, dispatcher: spy)
        XCTAssertEqual(failed, .failed)
        let denied = await ConsoleOperatorBridge.handle(body: body, authority: .none, dispatcher: spy)
        XCTAssertEqual(denied, .unauthorized)
        XCTAssertEqual(spy.commands.count, 2, "unauthorized request must never reach the dispatcher")
    }

    @MainActor
    func testOperatorBridgeTrustsOnlyConsoleMainFrameOrigin() {
        XCTAssertTrue(ConsoleWindowController.isTrustedOrigin(isMainFrame: true, scheme: "softmax-console", host: "app"))
        XCTAssertFalse(ConsoleWindowController.isTrustedOrigin(isMainFrame: false, scheme: "softmax-console", host: "app"))
        XCTAssertFalse(ConsoleWindowController.isTrustedOrigin(isMainFrame: true, scheme: "https", host: "app"))
        XCTAssertFalse(ConsoleWindowController.isTrustedOrigin(isMainFrame: true, scheme: "softmax-console", host: "evil"))
    }

    // MARK: Console Patches / Memories inspection bridge

    private let inspectionAuthority = ConsoleInspectionAuthority(nodes: [
        "Softmax.Runtime.Worker": .init(patchHistory: true, memoryQuery: true),
        "Softmax.Runtime.Quiet": .init(patchHistory: false, memoryQuery: false),
    ])

    private let liveScope = "softmax-mac/3"

    private func inspectParsed(_ body: Any, scope: String? = "softmax-mac/3") -> Result<ConsoleInspectionCommand, ConsoleInspectionFailure> {
        ConsoleInspectionBridge.parse(body, authority: inspectionAuthority, currentScope: scope)
    }

    private func memoryBody(address: String = "Softmax.Runtime.Worker", query: String = "q",
                            scope: String = "softmax-mac/3") -> [String: Any] {
        ["kind": "queryMemories", "address": address, "query": query, "scope": scope]
    }

    func testInspectionBridgeAcceptsOnlyAuthorizedMemoryQueries() {
        XCTAssertEqual(inspectParsed(memoryBody(query: "queue")),
            .success(.queryMemories(address: "Softmax.Runtime.Worker", query: "queue", scope: liveScope)))
        // An empty query is legal; the provider still authorizes the whole scope.
        XCTAssertEqual(inspectParsed(memoryBody(query: "")),
            .success(.queryMemories(address: "Softmax.Runtime.Worker", query: "", scope: liveScope)))
        XCTAssertEqual(inspectParsed(memoryBody(address: "Softmax.Runtime.Quiet")), .failure(.unauthorized))
        XCTAssertEqual(inspectParsed(memoryBody(address: "Softmax.Runtime.Unknown")), .failure(.unauthorized))
        XCTAssertEqual(ConsoleInspectionBridge.parse(memoryBody(), authority: .none, currentScope: liveScope),
                       .failure(.unauthorized))
    }

    func testInspectionBridgeBindsRequestsToTheLiveSnapshotScope() {
        // Stale generation, imported-snapshot scope, or no live scope: never forwarded.
        XCTAssertEqual(inspectParsed(memoryBody(scope: "softmax-mac/2")), .failure(.unavailable))
        XCTAssertEqual(inspectParsed(memoryBody(scope: "imported/evil")), .failure(.unavailable))
        XCTAssertEqual(inspectParsed(memoryBody(), scope: nil), .failure(.unavailable))
        // A request with no scope at all is malformed.
        var legacy = memoryBody(); legacy.removeValue(forKey: "scope")
        XCTAssertEqual(inspectParsed(legacy), .failure(.malformed))
    }

    @MainActor
    func testRuntimeGenerationKeepsTheScopeAndRetiresTheQueryBinding() async throws {
        let model = ShellModel(testing: true)
        func snapshot() throws -> (scope: String, binding: String) {
            let text = try XCTUnwrap(ConsoleSnapshotBuilder.jsonString(model: model))
            let obj = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
            return (try XCTUnwrap(obj["scope"] as? String), try XCTUnwrap(obj["queryBinding"] as? String))
        }
        let before = try snapshot()
        let generation = model.runtime.generation
        await model.runtime.stop()
        XCTAssertNotEqual(model.runtime.generation, generation)
        let after = try snapshot()
        XCTAssertEqual(after.scope, before.scope)
        XCTAssertNotEqual(after.binding, before.binding)

        let spy = InspectionSpy()
        // Neither the old binding nor the scope, which did not change, is accepted.
        for stale in [before.binding, after.scope] {
            let refused = await ConsoleInspectionBridge.handle(body: memoryBody(scope: stale), authority: inspectionAuthority,
                                                               provider: spy, currentScope: after.binding)
            XCTAssertEqual(refused, .failure(.unavailable), stale)
        }
        XCTAssertEqual(spy.queries, [])
        XCTAssertFalse(ConsoleWindowController.replyStillAuthorized(
            windowVisible: true, capturedAuthority: inspectionAuthority, currentAuthority: inspectionAuthority,
            capturedProvider: spy, currentProvider: spy, capturedScope: before.binding, currentScope: after.binding))
    }

    func testInspectionBridgeRejectsMalformedRequests() {
        let base = memoryBody()
        var other = base; other["actor"] = "x"           // no actor/owner selectors
        XCTAssertEqual(inspectParsed(other), .failure(.malformed))
        other = base; other["kind"] = "writeMemory"       // no write kind exists
        XCTAssertEqual(inspectParsed(other), .failure(.malformed))
        other = base; other["query"] = 7
        XCTAssertEqual(inspectParsed(other), .failure(.malformed))
        other = base; other["scope"] = 7
        XCTAssertEqual(inspectParsed(other), .failure(.malformed))
        other = base; other["query"] = String(repeating: "a", count: ConsoleInspectionLimits.maxQueryBytes + 1)
        XCTAssertEqual(inspectParsed(other), .failure(.malformed))
        other = base; other["query"] = "a\u{0}b"
        XCTAssertEqual(inspectParsed(other), .failure(.malformed))
        other = base; other["address"] = ""
        XCTAssertEqual(inspectParsed(other), .failure(.malformed))
        other = base; other["address"] = String(repeating: "a", count: ConsoleInspectionLimits.maxAddressLength + 1)
        XCTAssertEqual(inspectParsed(other), .failure(.malformed))
        XCTAssertEqual(inspectParsed("string"), .failure(.malformed))
        XCTAssertEqual(inspectParsed(["kind": "queryMemories"]), .failure(.malformed))
    }

    @MainActor
    func testInspectionBridgeHandleFailsClosedAndMapsErrorsGenerically() async {
        let body = memoryBody()
        let none = await ConsoleInspectionBridge.handle(body: body, authority: inspectionAuthority, provider: nil, currentScope: liveScope)
        XCTAssertEqual(none, .failure(.unavailable))
        let spy = InspectionSpy()
        let ok = await ConsoleInspectionBridge.handle(body: body, authority: inspectionAuthority, provider: spy, currentScope: liveScope)
        XCTAssertEqual(ok, .success([["id": "m1", "ts": "", "summary": "s", "content": "<b>x</b>"]]))
        spy.shouldThrow = true
        let failed = await ConsoleInspectionBridge.handle(body: body, authority: inspectionAuthority, provider: spy, currentScope: liveScope)
        XCTAssertEqual(failed, .failure(.failed))
        let denied = await ConsoleInspectionBridge.handle(body: body, authority: .none, provider: spy, currentScope: liveScope)
        XCTAssertEqual(denied, .failure(.unauthorized))
        let stale = await ConsoleInspectionBridge.handle(body: memoryBody(scope: "softmax-mac/2"), authority: inspectionAuthority,
                                                         provider: spy, currentScope: liveScope)
        XCTAssertEqual(stale, .failure(.unavailable))
        let oversized = memoryBody(query: String(repeating: "a", count: ConsoleInspectionLimits.maxMessageBytes))
        let big = await ConsoleInspectionBridge.handle(body: oversized, authority: inspectionAuthority, provider: spy, currentScope: liveScope)
        XCTAssertEqual(big, .failure(.malformed))
        XCTAssertEqual(spy.queries, ["q", "q"], "unauthorized, stale-scope or oversized requests must never reach the provider")
    }

    @MainActor
    func testReplyIsRefusedWhenStateChangesWhileProviderIsInFlight() {
        let provider = InspectionSpy()
        let other = InspectionSpy()
        let decide = { (visible: Bool, current: ConsoleInspectionAuthority, currentProvider: (any ConsoleInspectionProvider)?, scope: String) in
            ConsoleWindowController.replyStillAuthorized(
                windowVisible: visible,
                capturedAuthority: self.inspectionAuthority, currentAuthority: current,
                capturedProvider: provider, currentProvider: currentProvider,
                capturedScope: self.liveScope, currentScope: scope)
        }
        XCTAssertTrue(decide(true, inspectionAuthority, provider, liveScope))
        XCTAssertFalse(decide(false, inspectionAuthority, provider, liveScope), "Console closed while awaiting")
        XCTAssertFalse(decide(true, .none, provider, liveScope), "authority revoked while awaiting")
        XCTAssertFalse(decide(true, ConsoleInspectionAuthority(nodes: ["Softmax.Runtime.Worker": .init(memoryQuery: true)]),
                              provider, liveScope), "authority changed while awaiting")
        XCTAssertFalse(decide(true, inspectionAuthority, nil, liveScope), "provider went away while awaiting")
        XCTAssertFalse(decide(true, inspectionAuthority, other, liveScope), "provider replaced while awaiting")
        XCTAssertFalse(decide(true, inspectionAuthority, provider, "softmax-mac/4"), "runtime generation advanced while awaiting")
        XCTAssertFalse(ConsoleWindowController.replyStillAuthorized(
            windowVisible: true, capturedAuthority: inspectionAuthority, currentAuthority: inspectionAuthority,
            capturedProvider: nil, currentProvider: nil, capturedScope: liveScope, currentScope: liveScope),
            "a reply is never authorized without a live provider")
    }

    @MainActor
    func testHiddenConsoleHasNoWindowAndProviderlessControllerHoldsNoHistory() {
        let model = ShellModel(testing: true)
        let controller = ConsoleWindowController(model: model, onVisibilityChanged: {})
        XCTAssertNil(controller.window, "no window until show(): a hidden Console cannot answer queries")
        XCTAssertFalse(controller.isReplyStillAuthorized(authority: .none, provider: nil,
                                                         scope: ConsoleSnapshotBuilder.queryBinding(model: model)))
        XCTAssertEqual(controller.inspectionAuthority, .none)
    }

    func testInspectionAddressDerivationMatchesTheUIModel() {
        let seg = ConsoleInspectionBridge.nodeSegment
        XCTAssertEqual(seg(["id": "a", "label": "Host Runtime"]), "HostRuntime")
        XCTAssertEqual(seg(["id": "a", "label": "  Host \t Runtime\n "]), "HostRuntime", "all \\s runs removed, like label.replace(/\\s+/g,'')")
        XCTAssertEqual(seg(["id": "a", "label": "Host\u{00A0}Runtime"]), "HostRuntime", "NBSP is JS whitespace")
        XCTAssertEqual(seg(["id": "a", "label": "   "]), "a", "blank label falls back to id")
        XCTAssertEqual(seg(["id": "fallback id"]), "fallbackid")
        XCTAssertEqual(seg(["id": "a", "label": "X", "segment": "  Seg  "]), "Seg", "segment is trimmed, not stripped")
        XCTAssertEqual(seg(["id": "a", "label": "Host Runtime", "segment": "   "]), "HostRuntime", "blank segment falls back")
    }

    func testInspectionBridgeBoundsAndClipsProviderOutput() {
        let many = (0..<(ConsoleInspectionLimits.maxResults + 10)).map { ConsoleMemoryRecord(id: "m\($0)") }
        XCTAssertEqual(ConsoleInspectionBridge.memoryJSON(many).count, ConsoleInspectionLimits.maxResults)
        let manyPatches = (0..<(ConsoleInspectionLimits.maxPatches + 10)).map { ConsolePatchRecord(id: "p\($0)") }
        XCTAssertEqual(ConsoleInspectionBridge.patchJSON(manyPatches).count, ConsoleInspectionLimits.maxPatches)
        let huge = ConsolePatchRecord(id: "p", diff: String(repeating: "d", count: ConsoleInspectionLimits.maxDiffBytes + 100))
        XCTAssertEqual(ConsoleInspectionBridge.patchJSON([huge])[0]["diff"]?.utf8.count, ConsoleInspectionLimits.maxDiffBytes)
        // Truncation never splits a UTF-8 scalar.
        let clipped = ConsoleInspectionBridge.clip("ééé", 3)
        XCTAssertEqual(clipped, "é")
        XCTAssertEqual(ConsoleInspectionBridge.clip("abc", 3), "abc")
    }

    @MainActor
    func testInspectionBridgeTrustsOnlyConsoleMainFrameOrigin() {
        XCTAssertTrue(ConsoleWindowController.isTrustedInspectionOrigin(isMainFrame: true, scheme: "softmax-console", host: "app"))
        XCTAssertFalse(ConsoleWindowController.isTrustedInspectionOrigin(isMainFrame: false, scheme: "softmax-console", host: "app"))
        XCTAssertFalse(ConsoleWindowController.isTrustedInspectionOrigin(isMainFrame: true, scheme: "https", host: "app"))
        XCTAssertFalse(ConsoleWindowController.isTrustedInspectionOrigin(isMainFrame: true, scheme: "softmax-console", host: "evil"))
    }

    @MainActor
    func testConsoleSnapshotAnnotatesOnlyAuthorizedNodes() throws {
        let model = ShellModel(testing: true)
        let none = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(XCTUnwrap(ConsoleSnapshotBuilder.jsonString(model: model)).utf8)) as? [String: Any])
        XCTAssertFalse(String(decoding: try JSONSerialization.data(withJSONObject: none), as: UTF8.self).contains("\"sessions\""))
        let authority = ConsoleOperatorAuthority(nodes: ["Softmax.Runtime.Host": .init(eventTypes: ["host.ping"], sessionIDs: ["s-9"])])
        let text = try XCTUnwrap(ConsoleSnapshotBuilder.jsonString(model: model, authority: authority))
        let obj = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
        let root = try XCTUnwrap(obj["root"] as? [String: Any])
        let runtime = try XCTUnwrap((root["children"] as? [[String: Any]])?.first)
        let host = try XCTUnwrap((runtime["children"] as? [[String: Any]])?.first)
        XCTAssertEqual((host["sessions"] as? [[String: Any]])?.first?["id"] as? String, "s-9")
        let requests = (host["ioContract"] as? [String: Any])?["requests"] as? [[String: Any]]
        XCTAssertEqual(requests?.first?["name"] as? String, "host.ping")
        XCTAssertNil(runtime["sessions"])
    }

    @MainActor
    func testConsoleSnapshotAnnotatesOnlyInspectableNodesAndNeverPrefillsMemories() throws {
        let model = ShellModel(testing: true)
        let plain = try XCTUnwrap(ConsoleSnapshotBuilder.jsonString(model: model))
        XCTAssertFalse(plain.contains("\"patches\""), "no inspection authority: no patches/memories in snapshot")
        XCTAssertFalse(plain.contains("\"memories\""))
        let authority = ConsoleInspectionAuthority(nodes: [
            "Softmax.Runtime.Host": .init(patchHistory: true, memoryQuery: true),
        ])
        let patches = ["Softmax.Runtime.Host": [ConsolePatchRecord(id: "p1", summary: "Tune", diff: "--- a\n+++ b")]]
        let text = try XCTUnwrap(ConsoleSnapshotBuilder.jsonString(model: model, inspection: authority, patches: patches))
        let obj = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
        let root = try XCTUnwrap(obj["root"] as? [String: Any])
        let runtime = try XCTUnwrap((root["children"] as? [[String: Any]])?.first)
        let host = try XCTUnwrap((runtime["children"] as? [[String: Any]])?.first)
        let telemetry = try XCTUnwrap(host["telemetry"] as? [String: Any])
        XCTAssertEqual((telemetry["patches"] as? [[String: String]])?.first?["id"], "p1")
        // Memories are present-but-empty ("No memories"), never prefilled: content only on explicit query.
        XCTAssertEqual((telemetry["memories"] as? [Any])?.count, 0)
        XCTAssertNil((runtime["telemetry"] as? [String: Any])?["patches"], "un-granted parent stays untouched")
    }

    func testAnnotateIgnoresUngrantedNodesEvenWhenPatchesAreSupplied() throws {
        let root: [String: Any] = [
            "id": "softmax", "label": "Softmax",
            "children": [
                ["id": "rt", "label": "Runtime",
                 "children": [
                    ["id": "w", "label": "Worker"],
                    ["id": "q", "label": "Quiet"],
                 ]] as [String: Any],
            ],
        ]
        let authority = ConsoleInspectionAuthority(nodes: [
            "Softmax.Runtime.Worker": .init(patchHistory: true),
            "Softmax.Runtime.Quiet": .init(patchHistory: false, memoryQuery: false),
        ])
        // The host (wrongly or maliciously) supplies history for an un-granted node and an unknown one.
        let patches = [
            "Softmax.Runtime.Worker": [ConsolePatchRecord(id: "ok")],
            "Softmax.Runtime.Quiet": [ConsolePatchRecord(id: "leak")],
            "Softmax.Nowhere": [ConsolePatchRecord(id: "ghost")],
        ]
        let out = ConsoleInspectionBridge.annotate(root: root, authority: authority, patches: patches)
        let text = String(data: try JSONSerialization.data(withJSONObject: out), encoding: .utf8) ?? ""
        XCTAssertTrue(text.contains("\"ok\""))
        XCTAssertFalse(text.contains("leak"), "un-granted node must never receive patches")
        XCTAssertFalse(text.contains("ghost"))
        XCTAssertFalse(text.contains("\"memories\""), "no memoryQuery grant: no memories key")
    }

    @MainActor
    func testPresenceTimerRemainsActiveUntilBothPresentationsClose() {
        let model = ShellModel(testing: true)
        let host = model.faceHost
        for closeConversationFirst in [false, true] {
            host.setVisible(true)
            host.setConversationVisible(true)
            XCTAssertTrue(host.renderingActive)
            if closeConversationFirst { host.setConversationVisible(false) }
            else { host.setVisible(false) }
            XCTAssertTrue(host.renderingActive)
            if closeConversationFirst { host.setVisible(false) }
            else { host.setConversationVisible(false) }
            XCTAssertFalse(host.renderingActive)
            host.setConversationVisible(true)
            XCTAssertTrue(host.renderingActive)
            host.setConversationVisible(false)
            XCTAssertFalse(host.renderingActive)
        }
    }

    @MainActor
    func testOrbAndStandaloneFaceOwnIndependentVisibility() {
        let model = ShellModel(testing: true)
        let host = model.faceHost
        host.setOrbVisible(true)
        host.setVisible(true)
        host.setVisible(false)
        XCTAssertTrue(host.renderingActive)
        XCTAssertFalse(host.visible)
        host.setOrbVisible(false)
        XCTAssertFalse(host.renderingActive)
        host.setVisible(true)
        host.setOrbVisible(true)
        host.setOrbVisible(false)
        XCTAssertTrue(host.renderingActive)
        host.setVisible(false)
        XCTAssertFalse(host.renderingActive)
    }

    @MainActor
    func testSpeechClockRunsOnlyWhileSpeaking() async throws {
        let host = ShellModel(testing: true).faceHost
        host.setVisible(true)
        XCTAssertFalse(host.speechClockRunning)
        host.setVisible(false)
        _ = host.beginSpeech()
        XCTAssertTrue(host.speechClockRunning, "playback is followed even while the face is hidden")
        host.stopRealtime()
        for _ in 0..<100 where host.speechClockRunning { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertFalse(host.speechClockRunning)
    }

    @MainActor
    func testVoiceRoutePreservesHaloPresentation() {
        XCTAssertEqual(AppDelegate.canonicalAppRoute("chat", "voice"), "voice")
        XCTAssertEqual(AppDelegate.canonicalAppRoute("chat", "chat"), "chat")
        XCTAssertEqual(AppDelegate.canonicalAppRoute("face", "face"), "face")
    }

    @MainActor
    func testPaletteHasSeparateTypingAndPresenceActions() {
        var calls = 0
        let commands = SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: { calls += 1 }, about: {})
        let summon = commands.filter { $0.id == "summon-coglet" }
        XCTAssertEqual(summon.count, 1)
        XCTAssertEqual(summon.first?.title, "Show Babybear")
        XCTAssertFalse(commands.contains { $0.title.localizedCaseInsensitiveContains("face") })
        XCTAssertFalse(commands.contains { ["chat", "voice", "face"].contains($0.id) })
        for keyword in ["cogent", "coglet", "voice", "companion"] {
            XCTAssertTrue(summon.first?.keywords.contains(keyword) == true)
        }
        summon.first?.action()
        XCTAssertEqual(calls, 1)

        var hides = 0
        let hide = SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: { calls += 1 }, about: {},
                                          hideFace: { hides += 1 }).filter { $0.id == "summon-coglet" }
        XCTAssertEqual(hide.map(\.title), ["Hide Babybear"])
        hide.first?.action()
        XCTAssertEqual(hides, 1)
        XCTAssertEqual(calls, 1)
    }

    @MainActor
    func testMenuShowsOrHidesBabybearWhicheverApplies() throws {
        let model = ShellModel(testing: true)
        model.appSurfaceRoute = { [weak model] in $0 == "menu_bar" && model?.menuBarOpen == true ? "menu" : nil }
        model.appInteractionAllowed = { $0 == "menu_bar" }
        var calls: [String] = []
        let owner = SoftmaxStatusMenu(model: model, summonCoglet: { calls.append("show") },
            settings: {}, about: {}, quit: {}, searchCommands: {}, dismissOverlay: {},
            hideFace: { calls.append("hide") })
        defer { owner.removeSnapshotStatusItem() }
        for (visible, title, call) in [(false, "Show Babybear", "show"), (true, "Hide Babybear", "hide")] {
            model.faceHost.setVisible(visible)
            owner.menuNeedsUpdate(owner.testMenu)
            XCTAssertEqual(owner.testMenu.items.first { $0.identifier?.rawValue == "menu.summon_coglet" }?.title, title)
            owner.menuWillOpen(owner.testMenu)
            let request = try model.appControls.prepare(press("menu.summon_coglet"), sensitive: false)
            try model.appControls.perform(request, authorized: { true })
            XCTAssertEqual(calls.last, call)
            owner.menuDidClose(owner.testMenu)
            // A reply can show Babybear while the menu is open; the click still does what the title says.
            owner.menuNeedsUpdate(owner.testMenu)
            model.faceHost.setVisible(!visible)
            let item = try XCTUnwrap(owner.testMenu.items.first { $0.identifier?.rawValue == "menu.summon_coglet" })
            _ = item.target?.perform(item.action, with: item)
            RunLoop.main.run(until: Date().addingTimeInterval(0.05)) // the click runs after menu tracking ends
            XCTAssertEqual(calls.last, call)
        }
        model.faceHost.setVisible(false)
    }

    @MainActor
    func testBabybearShowsAtLaunchUnlessSomethingElseTakesItsPlace() {
        func shows(testing: Bool = false, headless: Bool = false, state: AppState = .idle, orb: Bool = false) -> Bool {
            FacePanelController.showsAtLaunch(testing: testing, headless: headless, state: state, orbEnabled: orb)
        }
        XCTAssertTrue(shows())
        XCTAssertTrue(shows(state: .offline), "a missing router must not hide Babybear")
        XCTAssertFalse(shows(testing: true))
        XCTAssertFalse(shows(headless: true))
        XCTAssertFalse(shows(state: .onboarding))
        XCTAssertFalse(shows(orb: true), "the orb already draws Babybear")

        let model = ShellModel(testing: true)
        let face = FacePanelController(shell: model)
        face.show()
        model.faceHost.hubConversation.begin("cccccccc-cccc-cccc-cccc-cccccccccccc")
        model.orbEnabled = true
        face.place { XCTFail("the orb replaces Babybear") }
        XCTAssertFalse(model.faceHost.visible)
        XCTAssertTrue(face.watchesEscape)
        XCTAssertNotNil(model.faceHost.hubConversation.turn, "swapping how Babybear is drawn must not stop a reply")
        model.ptt.setState(.listening)
        face.handleGlobalEscape()
        XCTAssertNotEqual(model.ptt.state, .listening, "Escape cancels unsent speech with the orb on")
        XCTAssertNil(model.faceHost.hubConversation.turn)
        model.orbEnabled = false
        face.place {}
        XCTAssertFalse(face.watchesEscape)
    }

    @MainActor
    func testEscapeDismissesOneLayerAndReachesOtherWindows() {
        let model = ShellModel(testing: true)
        let face = FacePanelController(shell: model)
        face.show()
        defer { face.hide() }
        var bubbleOpen = true
        face.onEscape = { defer { bubbleOpen = false }; return bubbleOpen }
        let settings = NSWindow(contentRect: .init(x: 0, y: 0, width: 10, height: 10), styleMask: [.titled],
                                backing: .buffered, defer: true)
        settings.isReleasedWhenClosed = false

        XCTAssertFalse(face.handleLocalEscape(keyWindow: settings), "Settings keeps its own Escape")
        XCTAssertTrue(bubbleOpen)
        model.faceHost.hubConversation.begin("cccccccc-cccc-cccc-cccc-cccccccccccc")
        XCTAssertTrue(face.handleLocalEscape(keyWindow: nil))
        XCTAssertFalse(bubbleOpen, "the first Escape closes the bubble")
        XCTAssertNotNil(model.faceHost.hubConversation.turn, "closing the bubble does not stop the turn")
        // The nonactivating bubble can return the keyboard to the previous app.
        face.handleGlobalEscape()
        XCTAssertNil(model.faceHost.hubConversation.turn)
        XCTAssertTrue(model.faceHost.visible, "the second Escape stops only the turn")
        face.handleGlobalEscape()
        XCTAssertFalse(model.faceHost.visible, "the third Escape hides Babybear")
        XCTAssertFalse(face.watchesEscape)
        face.show()
        XCTAssertTrue(model.faceHost.visible, "Show Babybear brings him back")
        XCTAssertTrue(face.watchesEscape)

        model.faceHost.hubConversation.begin("cccccccc-cccc-cccc-cccc-cccccccccccc")
        face.handleGlobalEscape()
        XCTAssertNil(model.faceHost.hubConversation.turn, "a stray Escape still stops a reply")
        face.handleGlobalEscape()
        XCTAssertTrue(model.faceHost.visible, "a stray Escape must not hide Babybear")
        XCTAssertTrue(face.handleLocalEscape(keyWindow: nil))
        XCTAssertFalse(model.faceHost.visible)
    }

    @MainActor
    func testEscapeSequenceExpiresAndUnrelatedInputDisarmsIt() {
        let model = ShellModel(testing: true)
        let face = FacePanelController(shell: model)
        face.show()
        defer { face.hide() }
        var now: TimeInterval = 10
        face.escapeClock = { now }
        face.beginEscapeSequence()
        now += 4
        face.handleGlobalEscape()
        XCTAssertTrue(model.faceHost.visible, "old interaction is not dismissal intent")
        face.beginEscapeSequence()
        face.endEscapeSequence()
        face.handleGlobalEscape()
        XCTAssertTrue(model.faceHost.visible, "typing or clicking elsewhere ends the sequence")
        let otherWindow = NSWindow(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
        otherWindow.isReleasedWhenClosed = false
        face.beginEscapeSequence()
        XCTAssertFalse(face.handleLocalEscape(keyWindow: otherWindow))
        face.handleGlobalEscape()
        XCTAssertTrue(model.faceHost.visible, "another Softmax window keeps Escape")
    }

    @MainActor
    func testEscapeLeavesFloatingOrbEnabled() {
        let model = ShellModel(testing: true)
        model.orbEnabled = true
        let face = FacePanelController(shell: model)
        face.place {}
        face.beginEscapeSequence()
        face.handleGlobalEscape()
        XCTAssertFalse(model.faceHost.visible)
        XCTAssertTrue(model.orbEnabled, "the orb remains available for summoning")
        XCTAssertTrue(face.watchesEscape)
        model.orbEnabled = false
        face.place {}
    }

    @MainActor
    func testActionPriorityAndHealthyOmission() {
        for attention in [false, true] {
            for permissions in [false, true] {
                for update in [false, true] {
                    let expected: MenuAction? = attention ? .attention : permissions ? .permissions : update ? .update : nil
                    XCTAssertEqual(MenuAction.resolve(needsAttention: attention, permissionsNeeded: permissions,
                        updateAvailable: update), expected)
                }
            }
        }
    }

    @MainActor
    func testPermissionsActionRoutesToPermissionsAndAttentionWins() throws {
        var settingsCalls = 0
        try withStatusMenu(searchCommands: {}, settings: { settingsCalls += 1 }) { owner, menu, model in
            model.permissions = .init(microphone: .denied, inputMonitoring: .granted)
            owner.menuNeedsUpdate(menu)
            XCTAssertEqual(menu.items.first?.title, "Permissions Needed…")
            XCTAssertTrue(try XCTUnwrap(menu.items.first).isEnabled)
            owner.menuWillOpen(menu)
            let request = try model.appControls.prepare(press("menu.permissions"), sensitive: false)
            try model.appControls.perform(request, authorized: { true })
            XCTAssertEqual(model.selectedTab, .permissions)
            XCTAssertEqual(settingsCalls, 1)
            owner.menuDidClose(menu)

            model.message = "Test attention"
            owner.menuNeedsUpdate(menu)
            XCTAssertEqual(menu.items.first?.title, "Needs Attention — Open Settings…")
            XCTAssertFalse(menu.items.contains { $0.identifier?.rawValue == "menu.permissions" })
            owner.menuWillOpen(menu)
            let attention = try model.appControls.prepare(press("menu.needs_attention"), sensitive: false)
            try model.appControls.perform(attention, authorized: { true })
            XCTAssertEqual(settingsCalls, 2)
            XCTAssertThrowsError(try model.appControls.prepare(press("menu.permissions"), sensitive: false))
        }
    }

    @MainActor
    func testDismissOverlayIsConditionalAndKeepsEscapeShortcut() throws {
        try withStatusMenu(searchCommands: {}) { owner, menu, model in
            XCTAssertFalse(menu.items.contains { $0.identifier?.rawValue == "menu.native.dismiss_overlay" })
            model.overlayVisible = true
            owner.menuNeedsUpdate(menu)
            let index = try XCTUnwrap(menu.items.firstIndex { $0.identifier?.rawValue == "menu.native.dismiss_overlay" })
            XCTAssertEqual(menu.items[index - 1].identifier?.rawValue, "menu.summon_coglet")
            XCTAssertEqual(menu.items[index].keyEquivalent, "\u{1b}")
            XCTAssertTrue(menu.items[index].keyEquivalentModifierMask.isEmpty)
            model.overlayVisible = false
            owner.menuNeedsUpdate(menu)
            XCTAssertFalse(menu.items.contains { $0.identifier?.rawValue == "menu.native.dismiss_overlay" })
            model.annotationsVisible = true
            owner.menuNeedsUpdate(menu)
            XCTAssertTrue(menu.items.contains { $0.identifier?.rawValue == "menu.native.dismiss_overlay" })
            model.annotationsVisible = false
            owner.menuNeedsUpdate(menu)
            XCTAssertFalse(menu.items.contains { $0.identifier?.rawValue == "menu.native.dismiss_overlay" })
        }
    }

    @MainActor
    func testAvailableUpdatePresentsNativeUIWithoutRequiringANewCycle() {
        var calls = 0
        // An available update may still own its Sparkle session. Native menu
        // presentation must not use the adapter's new-cycle completion gate.
        UpdateController.presentAvailableUpdate(enabled: true, available: true) { calls += 1 }
        XCTAssertEqual(calls, 1)
        UpdateController.presentAvailableUpdate(enabled: false, available: true) { calls += 1 }
        UpdateController.presentAvailableUpdate(enabled: true, available: false) { calls += 1 }
        XCTAssertEqual(calls, 1)
    }

    @MainActor
    func testCommandsRegistryLabelAndInvocation() throws {
        var calls = 0
        try withStatusMenu(searchCommands: { calls += 1 }) { owner, menu, model in
            owner.menuWillOpen(menu)
            let item = try XCTUnwrap(menu.items.first { $0.identifier?.rawValue == "menu.commands" })
            XCTAssertEqual(item.title, "Commands…")
            XCTAssertEqual(item.keyEquivalent, "k")
            XCTAssertEqual(item.keyEquivalentModifierMask, .command)

            let page = try model.appControls.page(window: "menu_bar", limit: 128)
            guard case .array(let controls) = field("controls", in: page) else {
                return XCTFail("Missing menu controls")
            }
            let command = try XCTUnwrap(controls.first { field("id", in: $0) == .text("menu.commands") })
            XCTAssertEqual(field("label", in: command), .text("Commands… ⌘K"))

            let request = try model.appControls.prepare(press("menu.commands"), sensitive: false)
            try model.appControls.perform(request, authorized: { true })
            XCTAssertEqual(calls, 1)
        }
    }

    @MainActor
    func testDisabledCommandAndSensitiveQuitRefuseRegistryInvocation() throws {
        try withStatusMenu(searchCommands: { XCTFail("Disabled command invoked") },
                           quit: { XCTFail("Registry invoked native Quit") }) { owner, menu, model in
            owner.menuWillOpen(menu)
            let registry = model.appControls
            let request = try registry.prepare(press("menu.commands"), sensitive: false)
            let item = try XCTUnwrap(menu.items.first { $0.identifier?.rawValue == "menu.commands" })
            item.isEnabled = false
            XCTAssertThrowsError(try registry.perform(request, authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unavailable)
            }
            XCTAssertThrowsError(try registry.prepare(press("menu.quit"), sensitive: false)) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .permissionDenied)
            }
            let quit = try registry.prepare(press("menu.quit"), sensitive: true)
            XCTAssertThrowsError(try registry.perform(quit, authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unsupported)
            }
        }
    }

    @MainActor
    func testCloseUnmountsControlsAndReopenRejectsStaleRequest() throws {
        var calls = 0
        try withStatusMenu(searchCommands: { calls += 1 }) { owner, menu, model in
            let registry = model.appControls
            owner.menuWillOpen(menu)
            XCTAssertTrue(model.menuBarOpen)
            let stale = try registry.prepare(press("menu.commands"), sensitive: false)
            owner.menuDidClose(menu)
            XCTAssertFalse(model.menuBarOpen)
            XCTAssertFalse(registry.registrationInventory().contains { $0.window == "menu_bar" })
            XCTAssertThrowsError(try registry.prepare(press("menu.commands"), sensitive: false)) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .unavailable)
            }

            owner.menuNeedsUpdate(menu)
            owner.menuWillOpen(menu)
            XCTAssertThrowsError(try registry.perform(stale, authorized: { true })) {
                XCTAssertEqual($0 as? ControlRegistryFailure, .conflict)
            }
            XCTAssertEqual(calls, 0)
            let fresh = try registry.prepare(press("menu.commands"), sensitive: false)
            try registry.perform(fresh, authorized: { true })
            XCTAssertEqual(calls, 1)
        }
    }

    @MainActor
    private func withStatusMenu(
        searchCommands: @escaping () -> Void, quit: @escaping () -> Void = {}, settings: @escaping () -> Void = {},
        test: (SoftmaxStatusMenu, NSMenu, ShellModel) throws -> Void
    ) throws {
        let model = ShellModel(testing: true)
        model.appSurfaceRoute = { [weak model] in $0 == "menu_bar" && model?.menuBarOpen == true ? "menu" : nil }
        model.appInteractionAllowed = { $0 == "menu_bar" }
        let owner = SoftmaxStatusMenu(model: model, summonCoglet: {},
            settings: settings, about: {}, quit: quit, searchCommands: searchCommands, dismissOverlay: {})
        defer { owner.removeSnapshotStatusItem() }
        let menu = owner.testMenu
        defer { owner.menuDidClose(menu) }
        try test(owner, menu, model)
    }

    private func press(_ id: String) -> CBORValue {
        .map([.init("control", .text(id)), .init("verb", .text("press")), .init("window", .text("menu_bar"))])
    }

    private func field(_ name: String, in value: CBORValue) -> CBORValue? {
        guard case .map(let fields) = value else { return nil }
        return fields.first { $0.key == name }?.value
    }
}

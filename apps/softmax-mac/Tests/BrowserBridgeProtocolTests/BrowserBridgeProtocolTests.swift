import XCTest
import Combine
import Foundation
import AppKit
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers
import CogletTypes
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxBrowser)
import SoftmaxBrowser
#endif
#if canImport(SoftmaxScreen)
import SoftmaxScreen
#endif

// Logic tests for the S4a native half. They use injected code-signing verifiers: they prove the
// policy/ordering/fail-closed behaviour, NOT real Security.framework validation of a signed
// Softmax.app / Chromium (that needs a signed release build and is a documented release gate).

private struct FakeVerifier: CodeSigningVerifier {
    var team: String? = "ABCDE12345"
    var accept: @Sendable (CodeRequirement) -> Bool = { _ in true }
    func selfTeamID() -> String? { team }
    func verify(peer: PeerIdentity, requirement: CodeRequirement) throws {
        guard accept(requirement) else { throw BrowserBridgeError.permissionDenied("fake reject") }
    }
}

private let fixtureTrust = BrowserTrust(entries: [
    BrowserTrustEntry(kind: .chrome, displayName: "Fixture Chrome", bundleID: "com.example.Browser", teamID: "ZZZZZ99999",
                      extensionID: String(repeating: "a", count: 32), supportDirectory: "Fixture/Chrome"),
    BrowserTrustEntry(kind: .brave, displayName: "Unpinned", bundleID: "com.example.Brave", teamID: "ZZZZZ99999",
                      extensionID: nil, supportDirectory: "Fixture/Brave")
])

private func tempDirectory() throws -> URL {
    let base = URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
        .appendingPathComponent("sbb-\(UUID().uuidString.prefix(8))", isDirectory: true)
    try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
    return base
}

private func obj(_ fields: [String: BrowserJSON]) -> BrowserJSON { .object(fields) }

final class BrowserBridgeProtocolTests: XCTestCase {
    @MainActor
    func testSettingsPreviewNeverInstallsOrRemovesManifestsOrStartsSocket() throws {
        let directory = try tempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let name = "browser-preview-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let store = BrowserPolicyStore(defaults: defaults)
        let installer = BrowserManifestInstaller(applicationSupport: directory,
            hostExecutable: directory.appendingPathComponent("SoftmaxBrowserHost"))
        let entry = try XCTUnwrap(fixtureTrust.entry(for: .chrome))
        let manifest = installer.manifestURL(for: entry)
        let run = BrowserRunDirectory(url: directory.appendingPathComponent("run"))
        let service = BrowserBridgeService(store: store, trust: fixtureTrust, verifier: FakeVerifier(),
            runDirectory: run, permitsConnections: false, manifestInstaller: installer)
        service.enable(.chrome)
        XCTAssertTrue(service.enabled.isEmpty)
        XCTAssertTrue(store.enabledBrowsers.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: manifest.path))
        // Even an inherited opt-in must not resume network/manifest effects in a preview.
        store.enabledBrowsers = [.chrome]
        let inherited = BrowserBridgeService(store: store, trust: fixtureTrust, verifier: FakeVerifier(),
            runDirectory: run, permitsConnections: false, manifestInstaller: installer)
        try FileManager.default.createDirectory(at: manifest.deletingLastPathComponent(), withIntermediateDirectories: true)
        let sentinel = Data("untouched preview sentinel".utf8)
        try sentinel.write(to: manifest)
        inherited.disable(.chrome)
        inherited.pairOrResume()
        XCTAssertEqual(try Data(contentsOf: manifest), sentinel)
        XCTAssertEqual(store.enabledBrowsers, [.chrome])
        XCTAssertFalse(FileManager.default.fileExists(atPath: run.url.path))
        inherited.shutdown(); service.shutdown()
        // Nor may a preview pair by itself.
        defaults.removeObject(forKey: "browser.enabled")
        let fresh = BrowserBridgeService(store: store, trust: fixtureTrust, verifier: FakeVerifier(),
            runDirectory: run, permitsConnections: false, manifestInstaller: installer, isInstalled: { _ in true })
        fresh.pairOrResume()
        XCTAssertTrue(fresh.enabled.isEmpty)
        XCTAssertFalse(store.hasBrowserChoice)
        XCTAssertEqual(try Data(contentsOf: manifest), sentinel)
        XCTAssertFalse(FileManager.default.fileExists(atPath: run.url.path))
        fresh.shutdown()
    }

    /// Launching the app is enough to accept the extension: no switch, no link, no site list.
    /// Chrome still has to allow each site, and turning the browser off lasts across launches.
    @MainActor
    func testPairsAnInstalledBrowserByItselfUntilThePersonTurnsItOff() throws {
        let directory = try tempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let name = "browser-pair-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let store = BrowserPolicyStore(defaults: defaults)
        let run = BrowserRunDirectory(url: directory.appendingPathComponent("r", isDirectory: true))
        let entry = try XCTUnwrap(fixtureTrust.entry(for: .chrome))
        func launch(app: String = "A", team: String? = "ABCDE12345", installed: Bool = true) -> BrowserBridgeService {
            let service = BrowserBridgeService(store: store, trust: fixtureTrust, verifier: FakeVerifier(team: team),
                runDirectory: run, manifestInstaller: BrowserManifestInstaller(applicationSupport: directory,
                    hostExecutable: directory.appendingPathComponent("\(app)/SoftmaxBrowserHost")),
                isInstalled: { _ in installed })
            service.pairOrResume()
            return service
        }
        let manifest = BrowserManifestInstaller(applicationSupport: directory, hostExecutable: directory).manifestURL(for: entry)
        func manifestPath() throws -> String? {
            try BrowserJSON.parse(Data(contentsOf: manifest), maxBytes: 4096)["path"]?.stringValue
        }

        // Unsigned, or no browser to pair with: nothing is written, and a later launch may still pair.
        for service in [launch(team: nil), launch(installed: false)] {
            XCTAssertTrue(service.enabled.isEmpty)
            XCTAssertNil(service.message)
            service.shutdown()
        }
        // A switch that failed to turn on is not a choice to keep it off.
        let unsigned = launch(team: nil)
        unsigned.enable(.chrome)
        XCTAssertNotNil(unsigned.message)
        XCTAssertTrue(unsigned.enabled.isEmpty)
        unsigned.shutdown()
        XCTAssertFalse(store.hasBrowserChoice)
        XCTAssertFalse(FileManager.default.fileExists(atPath: manifest.path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: run.url.path))

        let paired = launch()
        XCTAssertEqual(paired.enabled, [.chrome], "the unpinned browser must stay off")
        XCTAssertEqual(paired.setupState(.chrome), .waitingForExtension)
        XCTAssertTrue(FileManager.default.fileExists(atPath: run.socketURL.path))
        XCTAssertEqual(store.allowedOrigins, [])
        XCTAssertTrue(store.snapshot().allSites)
        XCTAssertEqual(try manifestPath(), directory.appendingPathComponent("A/SoftmaxBrowserHost").path)
        paired.shutdown()

        let moved = launch(app: "B")
        XCTAssertEqual(try manifestPath(), directory.appendingPathComponent("B/SoftmaxBrowserHost").path)
        moved.disable(.chrome)
        moved.pairOrResume() // becoming active again must not undo it
        XCTAssertTrue(moved.enabled.isEmpty)
        moved.shutdown()

        let relaunched = launch()
        XCTAssertTrue(relaunched.enabled.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: manifest.path))
        relaunched.enable(.chrome)
        XCTAssertEqual(relaunched.enabled, [.chrome])
        relaunched.shutdown()
    }

    func testSetupLinkOnlyNamesAKnownBrowser() throws {
        XCTAssertEqual(BrowserSetupLink.kind(try XCTUnwrap(URL(string: "softmax://connect/chrome"))), .chrome)
        for text in ["softmax://connect", "softmax://connect/", "softmax://connect/firefox", "softmax://connect/chrome/x",
                     "softmax://connect/chrome?allow=https://example.com", "softmax://connect/chrome#x",
                     "softmax://settings/chrome", "https://connect/chrome"] {
            XCTAssertNil(BrowserSetupLink.kind(try XCTUnwrap(URL(string: text))), text)
        }
    }

    /// Turn Chrome on, let the extension's host connect, turn it off: what Settings shows at
    /// each step, and what a new connection is sent: the read that tells the extension it is
    /// connected, and the first poll of its switch. The two have no order between them.
    @MainActor
    func testSetupStateFollowsOptInConnectionAndOptOut() async throws {
        let directory = try tempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let name = "browser-setup-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let installer = BrowserManifestInstaller(applicationSupport: directory,
            hostExecutable: directory.appendingPathComponent("SoftmaxBrowserHost"))
        let run = BrowserRunDirectory(url: directory.appendingPathComponent("r", isDirectory: true))
        let service = BrowserBridgeService(store: BrowserPolicyStore(defaults: defaults), trust: fixtureTrust,
            verifier: FakeVerifier(), runDirectory: run, manifestInstaller: installer)
        defer { service.shutdown() }
        XCTAssertEqual(service.setupState(.chrome), .off)
        service.enable(.chrome)
        XCTAssertEqual(service.setupState(.chrome), .waitingForExtension)
        XCTAssertEqual(service.setupState(.brave), .off)

        let origin = try XCTUnwrap(fixtureTrust.entry(for: .chrome)?.extensionOrigin)
        let first = try await Task.detached {
            let connection = try BrowserSocketClient.connect(runDirectory: run,
                hello: { BrowserHello(token: $0, browser: .chrome, extensionOrigin: origin) }, verifier: FakeVerifier())
            // Read until both have come: a slow runner can let the switch poll repeat first.
            var sent: [BrowserJSON] = []
            while sent.count < 4, Set(sent.compactMap { $0["operation"]?.stringValue }).count < 2,
                  let data = try connection.receive(maxBytes: BrowserLimits.maxToBrowserMessageBytes) {
                sent.append(try BrowserJSON.parse(data, maxBytes: BrowserLimits.maxToBrowserMessageBytes))
            }
            return (connection, sent)
        }.value
        defer { first.0.close() }
        let sent = first.1
        XCTAssertEqual(Set(sent.compactMap { $0["operation"]?.stringValue }), ["browser.tabs", "extension.status"])
        let probe = try XCTUnwrap(sent.first { $0["operation"]?.stringValue == "browser.tabs" })
        XCTAssertEqual(probe["context"]?["attention"], .bool(true))
        XCTAssertEqual(service.setupState(.chrome), .connected)

        service.disable(.chrome)
        XCTAssertEqual(service.setupState(.chrome), .off)
    }

    // MARK: Operation allowlist / schema

    func testEvalAndInternalOperationsAreUnreachableForGuests() {
        for op in ["browser.eval", "task.begin", "task.end", "policy.configure", "browser.prepare_commit", "browser.nope"] {
            XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: op, args: obj([:])), op) {
                XCTAssertEqual($0 as? BrowserBridgeError, .unsupported("operation is not available"))
            }
        }
        XCTAssertFalse(BrowserOperationPolicy.outboundOperations.contains("browser.eval"))
    }

    func testCommitRejectsConfirmModeAndGuestAuthorization() throws {
        let step = obj(["kind": .string("submit"), "ref": .string("e1")])
        let good: [String: BrowserJSON] = ["tab_id": .int(1), "nav_seq": .int(2), "step": step, "summary": .string("Place order")]
        XCTAssertNoThrow(try BrowserOperationPolicy.validateGuest(operation: "browser.commit", args: obj(good)))
        for extra in ["confirm_mode", "authorization_nonce", "nonce", "preapproved"] {
            var args = good; args[extra] = .string("preapproved")
            XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.commit", args: obj(args)), extra)
        }
    }

    func testDownloadCommitAcceptsOnlyAnHTTPURLAndListingTakesNoArguments() throws {
        func commit(_ step: [String: BrowserJSON]) -> BrowserJSON {
            obj(["tab_id": .int(1), "nav_seq": .int(2), "step": obj(step), "summary": .string("Save the report")])
        }
        let good: [String: BrowserJSON] = ["kind": .string("download"), "url": .string("https://example.com/a.pdf")]
        XCTAssertNoThrow(try BrowserOperationPolicy.validateGuest(operation: "browser.commit", args: commit(good)))
        for url in ["file:///etc/passwd", "https://user:pw@example.com/a", ""] {
            var step = good; step["url"] = .string(url)
            XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.commit", args: commit(step)), url)
        }
        var named = good; named["filename"] = .string("../a")
        XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.commit", args: commit(named)))
        XCTAssertNoThrow(try BrowserOperationPolicy.validateGuest(operation: "browser.downloads", args: obj([:])))
        XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.downloads", args: obj(["tab_id": .int(1)])))
    }

    func testBookmarkStepAndSearchHaveClosedBoundedFields() throws {
        func commit(_ step: [String: BrowserJSON]) throws {
            _ = try BrowserOperationPolicy.validateGuest(operation: "browser.commit", args: obj([
                "tab_id": .int(1), "nav_seq": .int(2), "step": obj(step), "summary": .string("Save the page")]))
        }
        let good: [String: BrowserJSON] = ["kind": .string("bookmark"), "url": .string("https://example.com/a"), "title": .string("A")]
        XCTAssertNoThrow(try commit(good))
        for (key, value) in [("url", "javascript:alert(1)"), ("title", ""), ("title", String(repeating: "x", count: 97)), ("folder", "1")] {
            var step = good; step[key] = .string(value)
            XCTAssertThrowsError(try commit(step), key)
        }
        func search(_ args: [String: BrowserJSON]) throws {
            _ = try BrowserOperationPolicy.validateGuest(operation: "browser.bookmarks", args: obj(args))
        }
        XCTAssertNoThrow(try search(["query": .string("report")]))
        for args: [String: BrowserJSON] in [[:], ["query": .string("")], ["query": .string(String(repeating: "x", count: 129))],
                                            ["query": .string("a"), "folder": .string("1")]] {
            XCTAssertThrowsError(try search(args))
        }
    }

    func testHistorySearchHasOnlyBoundedOptionalFields() throws {
        func search(_ args: [String: BrowserJSON]) throws {
            _ = try BrowserOperationPolicy.validateGuest(operation: "browser.history", args: obj(args))
        }
        XCTAssertNoThrow(try search([:]))
        XCTAssertNoThrow(try search(["query": .string("report"), "start_ms": .int(0), "end_ms": .int(9_007_199_254_740_991)]))
        for args: [String: BrowserJSON] in [["query": .string("")], ["query": .string(String(repeating: "x", count: 129))],
                                            ["start_ms": .int(-1)], ["end_ms": .int(9_007_199_254_740_992)], ["approved": .bool(true)]] {
            XCTAssertThrowsError(try search(args))
        }
        XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.prepare_read", args: obj([:])))
    }

    func testScrollIntoViewTakesOneRefAndRunsOnlyInABatch() {
        let show: [String: BrowserJSON] = ["kind": .string("scroll_into_view"), "ref": .string("e1")]
        XCTAssertNoThrow(try BrowserOperationPolicy.validateStep(.object(show), sensitive: false))
        XCTAssertThrowsError(try BrowserOperationPolicy.validateStep(.object(show), sensitive: true))
        for bad in [["kind": .string("scroll_into_view")], show.merging(["dy_px": .int(1)]) { a, _ in a }] {
            XCTAssertThrowsError(try BrowserOperationPolicy.validateStep(.object(bad), sensitive: false))
        }
        // Relative scrolling is as before.
        XCTAssertNoThrow(try BrowserOperationPolicy.validateStep(.object(["kind": .string("scroll"), "dy_px": .int(-600)]), sensitive: false))
    }

    func testBatchRefusesSensitiveKindsAndUnknownKindsAndTooManySteps() {
        func batch(_ steps: [BrowserJSON]) -> BrowserJSON {
            obj(["tab_id": .int(1), "nav_seq": .int(1), "steps": .array(steps)])
        }
        for kind in ["submit", "accept_dialog", "upload", "download", "bookmark", "delete_cookies", "eval", "navigate"] {
            let step = obj(["kind": .string(kind), "ref": .string("e1"), "path": .string("/tmp/x")])
            XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.batch", args: batch([step])), kind)
        }
        let click = obj(["kind": .string("click"), "ref": .string("e1")])
        XCTAssertNoThrow(try BrowserOperationPolicy.validateGuest(operation: "browser.batch", args: batch([click])))
        let hide: [String: BrowserJSON] = ["kind": .string("hide")]
        let hideOne = hide.merging(["ref": .string("e1")]) { $1 }
        XCTAssertNoThrow(try BrowserOperationPolicy.validateGuest(operation: "browser.batch", args: batch([.object(hide), .object(hideOne)])))
        let hideBySelector = hide.merging(["selector": .string(".ad")]) { $1 }
        XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.batch", args: batch([.object(hideBySelector)])))
        XCTAssertThrowsError(try BrowserOperationPolicy.validateStep(.object(hide), sensitive: true))
        XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.batch", args: batch(Array(repeating: click, count: 21))))
        XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.batch", args: batch([])))
        let outOfRange = obj(["kind": .string("click_at"), "x_milli": .int(10_001), "y_milli": .int(0)])
        XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.batch", args: batch([outOfRange])))
    }

    func testQueryTakesAnExpressionAndNoScript() {
        func valid(_ extra: [String: BrowserJSON]) -> Bool {
            let args: [String: BrowserJSON] = ["tab_id": .int(7), "xpath": .string("//li"), "max_nodes": .int(50)]
            return (try? BrowserOperationPolicy.validateGuest(operation: "browser.query", args: .object(args.merging(extra) { $1 }))) != nil
        }
        XCTAssertTrue(valid([:]))
        XCTAssertTrue(valid(["ref": .string("e1"), "depth": .int(8), "columns": .array([.string("a/@href")])]))
        for extra: [String: BrowserJSON] in [
            ["script": .string("1")], ["selector": .string("li")], ["xpath": .string("")], ["max_nodes": .int(513)], ["depth": .int(9)],
            ["xpath": .string(String(repeating: "a", count: 1_025))], ["columns": .array([])], ["columns": .array([.int(1)])],
            ["columns": .array(Array(repeating: .string("a"), count: 13))]
        ] { XCTAssertFalse(valid(extra), "\(extra)") }
    }

    func testEditsAreClosedAndNameTheirPartsOneWay() {
        func valid(_ edit: [String: BrowserJSON]) -> Bool {
            let args: [String: BrowserJSON] = ["tab_id": .int(7), "nav_seq": .int(1), "edits": .array([.object(edit)])]
            return (try? BrowserOperationPolicy.validateGuest(operation: "browser.edit", args: .object(args))) != nil
        }
        let refs = BrowserJSON.array([.string("e1")])
        for edit: [String: BrowserJSON] in [
            ["kind": .string("look"), "look": .string("dark")], ["kind": .string("css"), "css": .string("p{color:red}")],
            ["kind": .string("style"), "refs": refs, "css": .string("color:red")], ["kind": .string("remove"), "xpath": .string("//aside")],
            ["kind": .string("text"), "items": .array([.object(["ref": .string("e1"), "text": .string("")])])],
            ["kind": .string("replace"), "find": .string("a"), "with": .string("")],
            ["kind": .string("insert"), "ref": .string("e1"), "where": .string("instead"), "html": .string("<p>x</p>")],
            ["kind": .string("move"), "refs": refs, "to": .string("e2"), "where": .string("end")],
            ["kind": .string("undo")], ["kind": .string("undo"), "steps": .int(1)],
            ["kind": .string("keep"), "for": .string("site"), "name": .string("Dark")]
        ] { XCTAssertTrue(valid(edit), "\(edit)") }
        for edit: [String: BrowserJSON] in [
            ["kind": .string("script"), "code": .string("1")], ["kind": .string("keep"), "for": .string("all"), "name": .string("Dark")], ["kind": .string("look"), "look": .string("odd")],
            ["kind": .string("remove")], ["kind": .string("remove"), "refs": refs, "xpath": .string("//a")], ["kind": .string("remove"), "refs": .array([])],
            ["kind": .string("move"), "refs": refs, "to": .string("e2"), "where": .string("instead")],
            ["kind": .string("css"), "css": .string("p{}"), "url": .string("x")], ["kind": .string("undo"), "steps": .int(0)],
            ["kind": .string("insert"), "ref": .string("e1"), "where": .string("end"), "html": .string(String(repeating: "a", count: 32_769))]
        ] { XCTAssertFalse(valid(edit), "\(edit)") }
    }

    func testKeptEditsAreNamedByIdExceptInAList() {
        func valid(_ args: [String: BrowserJSON]) -> Bool {
            (try? BrowserOperationPolicy.validateGuest(operation: "browser.kept", args: .object(args))) != nil
        }
        XCTAssertTrue(valid(["action": .string("list")]))
        for action in ["on", "off", "forget"] {
            XCTAssertTrue(valid(["action": .string(action), "id": .string("a")])); XCTAssertFalse(valid(["action": .string(action)]))
        }
        XCTAssertFalse(valid(["action": .string("list"), "id": .string("a")]))
        XCTAssertFalse(valid(["action": .string("add"), "id": .string("a")]))
    }

    func testOpenRejectsNonHTTPAndCredentialedURLs() {
        for url in ["chrome://settings", "file:///etc/passwd", "javascript:alert(1)", "data:text/html,x", "https://user:pw@example.com/"] {
            XCTAssertThrowsError(try BrowserOperationPolicy.validateGuest(operation: "browser.open", args: obj(["url": .string(url)])), url)
        }
        XCTAssertNoThrow(try BrowserOperationPolicy.validateGuest(operation: "browser.open", args: obj(["url": .string("https://example.com/a")])))
        XCTAssertEqual(BrowserOrigin.canonical(url: "HTTPS://Example.COM:443/x?y=1"), "https://example.com")
        XCTAssertEqual(BrowserOrigin.canonical(url: "http://example.com:8080/"), "http://example.com:8080")
    }

    func testJSONRejectsFloatsAndOversize() {
        XCTAssertThrowsError(try BrowserJSON.parse(Data(#"{"a":1.5}"#.utf8), maxBytes: 1_000))
        XCTAssertThrowsError(try BrowserJSON.parse(Data(#"{"a":18446744073709551615}"#.utf8), maxBytes: 1_000))
        XCTAssertThrowsError(try BrowserJSON.parse(Data(#"{"a":1}"#.utf8), maxBytes: 3))
        XCTAssertEqual(try BrowserJSON.parse(Data(#"{"a":true,"b":7}"#.utf8), maxBytes: 100), obj(["a": .bool(true), "b": .int(7)]))
        XCTAssertEqual(try BrowserJSON.parse(Data(#"{"dy_px":-1}"#.utf8), maxBytes: 100), obj(["dy_px": .int(-1)]))
    }

    // MARK: Envelope / framing

    func testRequestEnvelopeShapeAndInboundGrammar() throws {
        let id = String(repeating: "ab", count: 16)
        let ctx = BrowserTaskContext(taskID: "t1", taskLabel: "Label", allowedOrigins: ["https://example.com"])
        let data = try BrowserEnvelope.encodeRequest(id: id, operation: "browser.tabs", args: obj([:]), context: ctx)
        let parsed = try BrowserJSON.parse(data, maxBytes: 4_096)
        XCTAssertEqual(parsed["id"]?.stringValue, id)
        XCTAssertEqual(parsed["operation"]?.stringValue, "browser.tabs")
        XCTAssertEqual(parsed["context"]?["task_id"]?.stringValue, "t1")
        XCTAssertNil(parsed["context"]?["all_sites"], "a missing field means the list applies")
        XCTAssertNil(parsed["context"]?["can_restart"])
        XCTAssertThrowsError(try BrowserEnvelope.encodeRequest(id: id, operation: "browser.eval", args: obj([:]), context: ctx))

        // The extension may answer, send frames/events/kill/restart — never originate a request.
        XCTAssertEqual(try BrowserEnvelope.decodeInbound(Data(#"{"type":"restart"}"#.utf8)), .restart)
        XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(Data(#"{"type":"restart","task_id":"t1"}"#.utf8)))
        XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(Data(#"{"id":"\#(id)","operation":"browser.tabs","args":{}}"#.utf8)))
        XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(Data(#"{"type":"event","operation":"browser.commit","payload":{}}"#.utf8)))
        XCTAssertEqual(try BrowserEnvelope.decodeInbound(Data(#"{"type":"kill","reason":"user_toolbar_stop"}"#.utf8)), .kill(reason: "user_toolbar_stop"))
        XCTAssertEqual(try BrowserEnvelope.decodeInbound(Data(#"{"id":"\#(id)","error":{"code":"bogus","message":"x"}}"#.utf8)),
                       .failure(id: id, error: .internalError("x")))
        XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(Data(#"{"type":"event","operation":"browser.stopped","payload":{"reason":"other"}}"#.utf8)))
    }

    func testNativeAndSocketFramingRoundTrip() throws {
        let payload = Data("{\"a\":1}".utf8)
        let native = try BrowserFraming.encodeNative(payload)
        XCTAssertEqual(BrowserFraming.decodeNativeLength(native.prefix(4)), payload.count)
        let socket = try BrowserFraming.encodeSocket(payload)
        XCTAssertEqual(BrowserFraming.decodeSocketLength(socket.prefix(4)), payload.count)
        XCTAssertEqual(Array(socket.prefix(4)), [0, 0, 0, 7])
        XCTAssertThrowsError(try BrowserFraming.encodeNative(Data(count: BrowserLimits.maxToBrowserMessageBytes + 1)))
    }

    // MARK: Trust / fail closed

    func testReleaseChromePinsManifestAndRejectsOtherOriginsAndVendorIdentities() throws {
        let chrome = try XCTUnwrap(BrowserTrust.release.entry(for: .chrome))
        let origin = "chrome-extension://cknfnngnbjjibipdknkkbgiknfnjjkep/"
        XCTAssertEqual(chrome.extensionOrigin, origin)
        XCTAssertEqual(chrome.bundleID, "com.google.Chrome")
        XCTAssertEqual(chrome.teamID, "EQHXZ8M8AV")
        XCTAssertNil(chrome.unavailableReason)
        for entry in BrowserTrust.release.entries where entry.kind != .chrome {
            XCTAssertNil(entry.teamID)
            XCTAssertNil(entry.extensionID)
            XCTAssertNotNil(entry.unavailableReason)
        }
        let root = try tempDirectory()
        defer { try? FileManager.default.removeItem(at: root) }
        let installer = BrowserManifestInstaller(applicationSupport: root,
            hostExecutable: URL(fileURLWithPath: "/Applications/Softmax.app/Contents/Helpers/SoftmaxBrowserHost"))
        try installer.install(chrome)
        let manifest = try BrowserJSON.parse(Data(contentsOf: installer.manifestURL(for: chrome)), maxBytes: 4_096)
        XCTAssertEqual(manifest["allowed_origins"], .array([.string(origin)]))

        let dir = BrowserRunDirectory(url: root.appendingPathComponent("r", isDirectory: true))
        func run(_ caller: String, _ identifier: String, _ team: String) -> BrowserHostMain.ExitCode {
            BrowserHostMain.run(arguments: ["host", caller], parentPID: getppid(),
                trust: .release, verifier: FakeVerifier(accept: {
                    $0.identifier == identifier && $0.teamID == team
                }), runDirectory: dir, nativeIn: -1, nativeOut: -1, log: { _ in })
        }
        // Genuine pins pass trust policy and reach the intentionally absent app socket.
        XCTAssertEqual(run(origin, "com.google.Chrome", "EQHXZ8M8AV"), .appUnavailable)
        for other in ["chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/",
                      "chrome-extension://cknfnngnbjjibipdknkkbgiknfnjjkep/extra",
                      "chrome-extension://cknfnngnbjjibipdknkkbgiknfnjjkep.evil/"] {
            XCTAssertEqual(run(other, "com.google.Chrome", "EQHXZ8M8AV"), .wrongExtension)
        }
        XCTAssertEqual(run(origin, "com.google.Chrome", "WRONG12345"), .untrustedParent)
        XCTAssertEqual(run(origin, "com.example.Impostor", "EQHXZ8M8AV"), .untrustedParent)
    }

    func testReleaseTrustTableFailsClosedUntilRealIdentitiesAreConfigured() throws {
        for entry in BrowserTrust.release.entries {
            // Either fully configured with well-formed real values, or unavailable. Never half-configured.
            if entry.unavailableReason == nil {
                XCTAssertTrue(BrowserTrust.isValidExtensionID(entry.extensionID ?? ""))
                XCTAssertTrue(BrowserTrust.isValidTeamID(entry.teamID ?? ""))
            }
        }
        let installer = BrowserManifestInstaller(applicationSupport: try tempDirectory(), hostExecutable: URL(fileURLWithPath: "/Applications/Softmax.app/Contents/Helpers/SoftmaxBrowserHost"))
        let unconfigured = BrowserTrust.release.entries.filter { $0.unavailableReason != nil }
        for entry in unconfigured { XCTAssertThrowsError(try installer.install(entry)) }
    }

    func testManifestListsOnlyThePinnedOriginAndRefusesUnpinned() throws {
        let root = try tempDirectory()
        let installer = BrowserManifestInstaller(applicationSupport: root, hostExecutable: URL(fileURLWithPath: "/Applications/Softmax.app/Contents/Helpers/SoftmaxBrowserHost"))
        let chrome = fixtureTrust.entry(for: .chrome)!
        try installer.install(chrome)
        let json = try BrowserJSON.parse(Data(contentsOf: installer.manifestURL(for: chrome)), maxBytes: 4_096)
        XCTAssertEqual(json["allowed_origins"], .array([.string("chrome-extension://\(String(repeating: "a", count: 32))/")]))
        XCTAssertEqual(json["type"]?.stringValue, "stdio")
        XCTAssertThrowsError(try installer.install(fixtureTrust.entry(for: .brave)!))
        XCTAssertFalse(FileManager.default.fileExists(atPath: installer.manifestURL(for: fixtureTrust.entry(for: .brave)!).path))
        installer.remove(chrome)
        XCTAssertFalse(FileManager.default.fileExists(atPath: installer.manifestURL(for: chrome).path))
    }

    func testCodeRequirementRejectsInjection() {
        XCTAssertThrowsError(try CodeRequirement(identifier: "a\" or true or \"", teamID: "ABCDE12345"))
        XCTAssertThrowsError(try CodeRequirement(identifier: "com.softmax.app", teamID: "abc"))
        XCTAssertNoThrow(try CodeRequirement(identifier: "com.softmax.app", teamID: "ABCDE12345"))
    }

    // MARK: Run directory / token

    func testRunDirectoryIs0700TokenIs0600AndLooseTokenIsRejected() throws {
        let dir = BrowserRunDirectory(url: try tempDirectory().appendingPathComponent("run", isDirectory: true))
        try dir.prepare()
        var info = stat(); XCTAssertEqual(stat(dir.url.path, &info), 0)
        XCTAssertEqual(info.st_mode & 0o7777, 0o700)
        let token = try BrowserRunDirectory.newToken()
        try dir.writeToken(token)
        XCTAssertEqual(stat(dir.tokenURL.path, &info), 0)
        XCTAssertEqual(info.st_mode & 0o7777, 0o600)
        XCTAssertEqual(try dir.readToken(), token)
        chmod(dir.tokenURL.path, 0o644)
        XCTAssertThrowsError(try dir.readToken())
        chmod(dir.url.path, 0o755)
        try dir.prepare()
        XCTAssertEqual(stat(dir.url.path, &info), 0)
        XCTAssertEqual(info.st_mode & 0o7777, 0o700)
        XCTAssertTrue(BrowserRunDirectory.tokensEqual(token, token))
        XCTAssertFalse(BrowserRunDirectory.tokensEqual(token, String(token.reversed())))
    }

    // MARK: Socket authentication

    /// Fails with each of `errors` in turn, then accepts as the system does.
    private func failingAccept(_ errors: [Int32]) -> BrowserSocketServer.Accept {
        let pending = LockedBox<[Int32]>(errors)
        return { listenFD in
            var next: Int32?
            pending.mutate { if !$0.isEmpty { next = $0.removeFirst() } }
            if let next { return (-1, next) }
            return BrowserSocketServer.systemAccept(listenFD)
        }
    }

    func testTransientAcceptErrorsLeaveTheServerAcceptingTheNextClient() throws {
        let accepted = expectation(description: "host accepted")
        let ended = expectation(description: "server ended"); ended.isInverted = true
        let (server, dir, _) = try startServer(
            acceptClient: failingAccept([ECONNABORTED, EMFILE, ENFILE, EINTR]),
            onFailure: { _ in ended.fulfill() }, onHost: { _ in accepted.fulfill() })
        defer { server.stop() }
        let origin = try XCTUnwrap(fixtureTrust.entry(for: .chrome)?.extensionOrigin)
        let connection = try BrowserSocketClient.connect(runDirectory: dir,
            hello: { BrowserHello(token: $0, browser: .chrome, extensionOrigin: origin) }, verifier: FakeVerifier())
        defer { connection.close() }
        wait(for: [accepted, ended], timeout: 2)
    }

    /// A fatal accept error is reported, and the service serves again by itself.
    @MainActor
    func testServiceReportsAServerThatEndsAndStartsANewOne() async throws {
        let directory = try tempDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let name = "browser-restart-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let run = BrowserRunDirectory(url: directory.appendingPathComponent("r", isDirectory: true))
        let service = BrowserBridgeService(store: BrowserPolicyStore(defaults: defaults), trust: fixtureTrust,
            verifier: FakeVerifier(), runDirectory: run,
            manifestInstaller: BrowserManifestInstaller(applicationSupport: directory,
                hostExecutable: directory.appendingPathComponent("SoftmaxBrowserHost")),
            acceptClient: failingAccept([EBADF]), restartDelay: .milliseconds(100))
        defer { service.shutdown() }
        var failures: [Bool] = []
        let observation = service.$serverFailed.dropFirst().sink { failures.append($0) }
        defer { observation.cancel() }
        service.enable(.chrome)
        let firstToken = try run.readToken()

        let origin = try XCTUnwrap(fixtureTrust.entry(for: .chrome)?.extensionOrigin)
        let connect: @Sendable () throws -> BrowserBridgeConnection = {
            try BrowserSocketClient.connect(runDirectory: run,
                hello: { BrowserHello(token: $0, browser: .chrome, extensionOrigin: origin) }, verifier: FakeVerifier())
        }
        do {
            try await Task.detached { try connect() }.value.close()
            XCTFail("the first server should have ended")
        } catch {}
        for _ in 0..<500 where failures != [true, false] { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(failures, [true, false])
        XCTAssertNil(service.message)
        XCTAssertNotEqual(try run.readToken(), firstToken)
        let connection = try await Task.detached { try connect() }.value
        connection.close()
    }

    private func startServer(verifier: FakeVerifier = FakeVerifier(), enabled: Set<BrowserKind> = [.chrome],
                             acceptClient: @escaping BrowserSocketServer.Accept = BrowserSocketServer.systemAccept,
                             onFailure: @escaping @Sendable (BrowserSocketServer) -> Void = { _ in },
                             onHost: @escaping @Sendable (AuthenticatedBrowserHost) -> Void = { _ in }) throws
        -> (BrowserSocketServer, BrowserRunDirectory, String) {
        let dir = BrowserRunDirectory(url: try tempDirectory().appendingPathComponent("r", isDirectory: true))
        let token = try BrowserRunDirectory.newToken()
        let server = BrowserSocketServer(
            configuration: BrowserServerConfiguration(runDirectory: dir, token: token, trust: fixtureTrust, verifier: verifier,
                                                      enabledBrowsers: { enabled }),
            acceptClient: acceptClient, onFailure: onFailure, onHost: onHost)
        try server.start()
        return (server, dir, token)
    }

    func testSocketIsUnixOnlyAnd0600AndHandshakeAcceptsGoodHost() throws {
        let accepted = expectation(description: "host accepted")
        let (server, dir, _) = try startServer(onHost: { host in
            XCTAssertEqual(host.browser, .chrome); accepted.fulfill()
        })
        defer { server.stop() }
        var info = stat(); XCTAssertEqual(lstat(dir.socketURL.path, &info), 0)
        XCTAssertEqual(info.st_mode & S_IFMT, S_IFSOCK)
        XCTAssertEqual(info.st_mode & 0o7777, 0o600)
        let chrome = fixtureTrust.entry(for: .chrome)!
        let connection = try BrowserSocketClient.connect(
            runDirectory: dir,
            hello: { BrowserHello(token: $0, browser: .chrome, extensionOrigin: chrome.extensionOrigin!) },
            verifier: FakeVerifier())
        var address = sockaddr_storage(); var length = socklen_t(MemoryLayout<sockaddr_storage>.size)
        _ = withUnsafeMutablePointer(to: &address) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(connection.fd, $0, &length) } }
        XCTAssertEqual(Int32(address.ss_family), AF_UNIX)
        wait(for: [accepted], timeout: 5)
        connection.close()
        server.stop()
        XCTAssertFalse(FileManager.default.fileExists(atPath: dir.tokenURL.path))
    }

    func testServerRejectsWrongSignatureWrongTokenDisabledBrowserAndWrongOrigin() throws {
        let rejected = expectation(description: "no host accepted"); rejected.isInverted = true
        let chrome = fixtureTrust.entry(for: .chrome)!
        func attempt(server verifier: FakeVerifier, enabled: Set<BrowserKind>, hello: (String) -> BrowserHello, clientVerifier: FakeVerifier = FakeVerifier()) throws {
            let (server, dir, _) = try startServer(verifier: verifier, enabled: enabled, onHost: { _ in rejected.fulfill() })
            defer { server.stop() }
            do {
                let c = try BrowserSocketClient.connect(runDirectory: dir, hello: { hello($0) }, verifier: clientVerifier)
                c.close(); XCTFail("handshake should have been refused")
            } catch {}
        }
        try attempt(server: FakeVerifier(accept: { _ in false }), enabled: [.chrome],
                    hello: { BrowserHello(token: $0, browser: .chrome, extensionOrigin: chrome.extensionOrigin!) })
        try attempt(server: FakeVerifier(), enabled: [.chrome],
                    hello: { _ in BrowserHello(token: String(repeating: "0", count: 64), browser: .chrome, extensionOrigin: chrome.extensionOrigin!) })
        try attempt(server: FakeVerifier(), enabled: [],
                    hello: { BrowserHello(token: $0, browser: .chrome, extensionOrigin: chrome.extensionOrigin!) })
        try attempt(server: FakeVerifier(), enabled: [.chrome],
                    hello: { BrowserHello(token: $0, browser: .chrome, extensionOrigin: "chrome-extension://\(String(repeating: "b", count: 32))/") })
        try attempt(server: FakeVerifier(), enabled: [.brave, .chrome],
                    hello: { BrowserHello(token: $0, browser: .brave, extensionOrigin: "chrome-extension://\(String(repeating: "a", count: 32))/") })
        // The host also refuses an impostor server before it sends the token.
        try attempt(server: FakeVerifier(), enabled: [.chrome],
                    hello: { BrowserHello(token: $0, browser: .chrome, extensionOrigin: chrome.extensionOrigin!) },
                    clientVerifier: FakeVerifier(accept: { _ in false }))
        wait(for: [rejected], timeout: 0.5)
    }

    func testUnsignedServerNeverStarts() throws {
        let dir = BrowserRunDirectory(url: try tempDirectory().appendingPathComponent("r", isDirectory: true))
        let server = BrowserSocketServer(
            configuration: BrowserServerConfiguration(runDirectory: dir, token: try BrowserRunDirectory.newToken(), trust: fixtureTrust,
                                                      verifier: FakeVerifier(team: nil), enabledBrowsers: { [.chrome] }),
            onHost: { _ in })
        XCTAssertThrowsError(try server.start())
        XCTAssertFalse(FileManager.default.fileExists(atPath: dir.socketURL.path))
    }

    func testHostRefusesUntrustedParentAndWrongExtensionBeforeConnecting() throws {
        let dir = BrowserRunDirectory(url: try tempDirectory().appendingPathComponent("r", isDirectory: true))
        let chrome = fixtureTrust.entry(for: .chrome)!
        func run(_ args: [String], verifier: FakeVerifier) -> BrowserHostMain.ExitCode {
            BrowserHostMain.run(arguments: args, parentPID: getppid(), trust: fixtureTrust, verifier: verifier, runDirectory: dir,
                                nativeIn: -1, nativeOut: -1, log: { _ in })
        }
        XCTAssertEqual(run(["h"], verifier: FakeVerifier()), .usage)
        XCTAssertEqual(run(["h", chrome.extensionOrigin!], verifier: FakeVerifier(accept: { _ in false })), .untrustedParent)
        XCTAssertEqual(run(["h", "chrome-extension://\(String(repeating: "c", count: 32))/"], verifier: FakeVerifier()), .wrongExtension)
        XCTAssertEqual(run(["h", chrome.extensionOrigin!], verifier: FakeVerifier()), .appUnavailable)   // no server => no token sent
    }

    // MARK: Adapter: two-phase commit, mandatory consent, Kill, screenshots

    private final class Scripted: BrowserBridgeTransport, @unchecked Sendable {
        let lock = NSLock()
        var sent: [BrowserJSON] = []
        var reply: (@Sendable (BrowserJSON) -> [Data])?
        var adapterBox: AdapterBox?
        func send(_ data: Data) throws {
            let json = try BrowserJSON.parse(data, maxBytes: 1_000_000)
            lock.lock(); sent.append(json); lock.unlock()
            let messages = reply?(json) ?? []
            guard let box = adapterBox else { return }
            Task { for message in messages { await box.deliver(message) } }
        }
        func close() {}
        var operations: [String] { lock.lock(); defer { lock.unlock() }; return sent.compactMap { $0["operation"]?.stringValue } }
    }
    private actor AdapterBox {
        var adapter: BrowserBridgeAdapter?; var generation: UInt64 = 0
        func set(_ a: BrowserBridgeAdapter, _ g: UInt64) { adapter = a; generation = g }
        func deliver(_ data: Data) async { await adapter?.receive(data, generation: generation) }
    }
    private struct Consent: BrowserConsentPresenting {
        let answer: Bool
        let delayNs: UInt64
        let onRequest: @Sendable (BrowserConsentRequest) -> Void
        func requestConsent(_ request: BrowserConsentRequest) async -> Bool {
            onRequest(request); try? await Task.sleep(nanoseconds: delayNs); return answer
        }
        func cancelAll() async {}
    }


    private func makeAdapter(consent: Bool, delayNs: UInt64 = 0, allowed: [String] = ["https://shop.example"],
                             requests: LockedBox<[BrowserConsentRequest]> = .init([]),
                             script: @escaping @Sendable (BrowserJSON, (BrowserJSON) -> Data) -> [Data]) async -> (BrowserBridgeAdapter, Scripted) {
        let adapter = BrowserBridgeAdapter(
            policy: { BrowserPolicySnapshot(allowedOrigins: allowed, uploadRoots: ["/tmp/sbb-upload-root"]) },
            consent: Consent(answer: consent, delayNs: delayNs, onRequest: { r in requests.mutate { $0.append(r) } }),
            requestTimeoutNs: 2_000_000_000)
        let transport = Scripted(); let box = AdapterBox()
        transport.adapterBox = box
        transport.reply = { request in
            let id = request["id"]?.stringValue
            return script(request, { replyData(id, $0) })
        }
        let generation = await adapter.attach(transport)
        await box.set(adapter, generation)
        return (adapter, transport)
    }

    func testCommitPreparesThenConsentsThenCommitsWithHostNonce() async throws {
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let (adapter, transport) = await makeAdapter(consent: true, requests: requests) { request, ok in
            switch request["operation"]?.stringValue {
            case "browser.prepare_commit": return [ok(preparedJSON())]
            case "browser.commit":
                XCTAssertEqual(request["args"]?["authorization_nonce"]?.stringValue, "nonce-0123456789abcdef")
                return [ok(obj(["tab_id": .int(7), "nav_seq": .int(4), "url": .string("https://shop.example/done"), "extra": .string("dropped")]))]
            default: return []
            }
        }
        let result = try await adapter.perform("browser.commit", args: commitArgs, cogletID: "c1", taskLabel: "Checkout")
        XCTAssertEqual(transport.operations, ["browser.prepare_commit", "browser.commit"])
        XCTAssertEqual(result, obj(["tab_id": .int(7), "nav_seq": .int(4), "url": .string("https://shop.example/done")]))
        XCTAssertEqual(requests.value.count, 1)
        XCTAssertEqual(requests.value.first?.origin, "https://shop.example")
        XCTAssertEqual(requests.value.first?.action, "submit form")
    }

    private actor SuspendedPolicyConsent: BrowserConsentPresenting {
        let entered: XCTestExpectation
        var decision: CheckedContinuation<Bool, Never>?
        init(_ entered: XCTestExpectation) { self.entered = entered }
        func requestConsent(_ request: BrowserConsentRequest) async -> Bool {
            await withCheckedContinuation { continuation in
                decision = continuation
                entered.fulfill()
            }
        }
        func approve() { decision?.resume(returning: true); decision = nil }
        func cancelAll() { decision?.resume(returning: false); decision = nil }
    }

    /// Uses the production service's adapter wiring and the actual Settings policy store.
    /// Consent is suspended until the test mutates policy, never timed with sleeps.
    @MainActor
    private func pendingPolicyCommit(change: (BrowserPolicyStore) -> Void, denied: Bool) async throws {
        let name = "browser-policy-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let store = BrowserPolicyStore(defaults: defaults)
        store.allowedOrigins = ["https://shop.example"]
        store.uploadRoots = ["/tmp/sbb-upload-root"]
        let entered = expectation(description: "native confirmation suspended")
        let consent = SuspendedPolicyConsent(entered)
        let service = BrowserBridgeService(store: store, consent: consent, permitsConnections: false)
        let adapter = service.adapter
        let transport = Scripted(), box = AdapterBox()
        transport.adapterBox = box
        transport.reply = { request in
            switch request["operation"]?.stringValue {
            case "browser.prepare_commit": return [replyData(request["id"]?.stringValue, preparedJSON())]
            case "browser.commit": return [replyData(request["id"]?.stringValue,
                obj(["tab_id": .int(7), "nav_seq": .int(4), "url": .string("https://shop.example/done")]))]
            default: return []
            }
        }
        let generation = await adapter.attach(transport)
        await box.set(adapter, generation)
        let operation = Task { try await adapter.perform("browser.commit", args: commitArgs, cogletID: "c1") }
        await fulfillment(of: [entered], timeout: 2)
        XCTAssertEqual(transport.operations, ["browser.prepare_commit"])
        change(store)
        await consent.approve()
        if denied {
            do {
                _ = try await operation.value
                XCTFail("revoked policy still committed")
            } catch let error as BrowserBridgeError {
                XCTAssertEqual(error.code, "permission_denied")
            } catch { XCTFail("unexpected error: \(error)") }
            XCTAssertEqual(transport.operations, ["browser.prepare_commit"], "revoked nonce must never reach transport")
        } else {
            _ = try await operation.value
            XCTAssertEqual(transport.operations, ["browser.prepare_commit", "browser.commit"])
        }
        await adapter.shutdown()
    }

    @MainActor
    func testAllowedOriginRemovalDuringConsentNeverDispatchesCommit() async throws {
        try await pendingPolicyCommit(change: { $0.removeAllowedOrigin("https://shop.example") }, denied: true)
    }

    @MainActor
    func testOriginBlockingDuringConsentNeverDispatchesCommit() async throws {
        try await pendingPolicyCommit(change: { $0.blockedOrigins = ["https://shop.example"] }, denied: true)
    }

    @MainActor
    func testRemoveAndReallowDoesNotResurrectPendingConsent() async throws {
        try await pendingPolicyCommit(change: {
            $0.removeAllowedOrigin("https://shop.example")
            XCTAssertTrue($0.addAllowedOrigin("https://shop.example"))
        }, denied: true)
    }

    @MainActor
    func testUploadRootRevocationDuringConsentNeverDispatchesCommit() async throws {
        try await pendingPolicyCommit(change: { $0.uploadRoots = [] }, denied: true)
    }

    @MainActor
    func testUnchangedPolicyDuringConsentStillDispatchesCommit() async throws {
        try await pendingPolicyCommit(change: { _ in }, denied: false)
    }

    @MainActor
    func testNoOpSettingsWriteDoesNotRevokeConsent() async throws {
        try await pendingPolicyCommit(change: { $0.allowedOrigins = ["https://shop.example"] }, denied: false)
    }

    private struct RevokeAtDispatch: BrowserPolicyAuthority {
        let store: BrowserPolicyStore
        let reached: LockedBox<Bool>
        func dispatch(ifCurrent snapshot: BrowserPolicySnapshot, _ send: () throws -> Void) throws {
            reached.mutate { $0 = true }
            store.removeAllowedOrigin("https://shop.example")
            try store.dispatch(ifCurrent: snapshot, send)
        }
    }

    func testPolicyRevocationAtFinalSendWinsAfterPreflight() async throws {
        let name = "browser-policy-send-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let store = BrowserPolicyStore(defaults: defaults)
        store.allowedOrigins = ["https://shop.example"]
        let reached = LockedBox(false)
        let adapter = BrowserBridgeAdapter(policy: { store.snapshot() },
            consent: Consent(answer: true, delayNs: 0, onRequest: { _ in }),
            policyAuthority: RevokeAtDispatch(store: store, reached: reached))
        let transport = Scripted(), box = AdapterBox()
        transport.adapterBox = box
        transport.reply = { request in
            request["operation"]?.stringValue == "browser.prepare_commit"
                ? [replyData(request["id"]?.stringValue, preparedJSON())] : []
        }
        let generation = await adapter.attach(transport)
        await box.set(adapter, generation)
        await expectCode("permission_denied") {
            _ = try await adapter.perform("browser.commit", args: commitArgs, cogletID: "c1")
        }
        XCTAssertTrue(reached.value, "test must cross the post-consent preflight and reach final-send gate")
        XCTAssertEqual(transport.operations, ["browser.prepare_commit"])
        await adapter.shutdown()
    }

    func testDeclinedConsentNeverSendsCommit() async throws {
        let (adapter, transport) = await makeAdapter(consent: false) { request, ok in
            request["operation"]?.stringValue == "browser.prepare_commit" ? [ok(preparedJSON())] : []
        }
        await expectCode("permission_denied") { _ = try await adapter.perform("browser.commit", args: commitArgs, cogletID: "c1") }
        XCTAssertEqual(transport.operations, ["browser.prepare_commit"])
    }

    func testStaleNavSeqOrDisallowedOriginNeverReachesConsent() async throws {
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let (stale, _) = await makeAdapter(consent: true, requests: requests) { request, ok in
            request["operation"]?.stringValue == "browser.prepare_commit" ? [ok(preparedJSON(nav: 99))] : []
        }
        await expectCode("conflict") { _ = try await stale.perform("browser.commit", args: commitArgs, cogletID: "c1") }
        let (denied, _) = await makeAdapter(consent: true, allowed: ["https://other.example"], requests: requests) { request, ok in
            request["operation"]?.stringValue == "browser.prepare_commit" ? [ok(preparedJSON())] : []
        }
        await expectCode("permission_denied") { _ = try await denied.perform("browser.commit", args: commitArgs, cogletID: "c1") }
        XCTAssertTrue(requests.value.isEmpty)
    }

    func testKillDuringConsentCancelsAndNeverCommits() async throws {
        let (adapter, transport) = await makeAdapter(consent: true, delayNs: 500_000_000) { request, ok in
            request["operation"]?.stringValue == "browser.prepare_commit" ? [ok(preparedJSON())] : []
        }
        async let outcome: Result<BrowserJSON, Swift.Error> = {
            do { return .success(try await adapter.perform("browser.commit", args: commitArgs, cogletID: "c1")) }
            catch { return .failure(error) }
        }()
        try await Task.sleep(nanoseconds: 150_000_000)
        await adapter.kill(reason: "runtime_kill")
        let finished = await outcome
        switch finished {
        case .failure(let error): XCTAssertEqual(error as? BrowserBridgeError, .cancelled)
        case .success: XCTFail("commit survived Kill")
        }
        XCTAssertFalse(transport.operations.contains("browser.commit"))
        XCTAssertTrue(transport.sent.contains { $0["type"]?.stringValue == "kill" })
    }

    func testRevokedAuthorityAfterConsentNeverSendsCommit() async throws {
        let current = LockedBox(true)
        let (adapter, transport) = await makeAdapter(consent: true) { request, ok in
            guard request["operation"]?.stringValue == "browser.prepare_commit" else { return [] }
            current.mutate { $0 = false }
            return [ok(preparedJSON())]
        }
        await expectCode("cancelled") {
            _ = try await adapter.perform("browser.commit", args: commitArgs, cogletID: "c1", authorized: { current.value })
        }
        XCTAssertEqual(transport.operations, ["browser.prepare_commit"])
        XCTAssertFalse(transport.operations.contains("browser.commit"))
    }

    func testNavigationScopeRejectsOldMailboxAndNeverEntersGuestPayload() async throws {
        let events = LockedBox<[CBORValue]>([])
        let adapter = BrowserBridgeAdapter(policy: { .init() },
            consent: Consent(answer: false, delayNs: 0, onRequest: { _ in }))
        let generation = await adapter.attach(Scripted())
        let old = try XCTUnwrap(adapter.setEventHandler { _, payload in events.mutate { $0.append(payload) } })
        let current = try XCTUnwrap(adapter.setEventHandler { _, payload in events.mutate { $0.append(payload) } })
        XCTAssertNotEqual(old, current)
        let payload = obj(["tab_id": .int(1), "nav_seq": .int(2), "url": .string("https://example.com/")])
        func event(_ scope: String?) throws -> Data {
            var fields: [String: BrowserJSON] = ["type": .string("event"), "operation": .string("browser.navigated"), "payload": payload]
            if let scope { fields["observation_scope"] = .string(scope) }
            return try obj(fields).serialized()
        }
        XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(event(nil)))
        XCTAssertThrowsError(try BrowserEnvelope.decodeInbound(event("invalid")))
        await adapter.receive(try event(old), generation: generation)
        XCTAssertTrue(events.value.isEmpty)
        await adapter.receive(try event(current), generation: generation)
        XCTAssertEqual(events.value.count, 1)
        let bytes = try CBORCodec.encodeProfile(try XCTUnwrap(events.value.first))
        XCTAssertEqual(try CBORCodec.encodeProfile(.map([
            .init("tab_id", .unsigned(1)), .init("nav_seq", .unsigned(2)), .init("url", .text("https://example.com/"))])), bytes)
        XCTAssertFalse(String(decoding: bytes, as: UTF8.self).contains(current))
        // Toolbar Kill intentionally has no mailbox scope and revokes the new one.
        await adapter.receive(Data(#"{"type":"kill","reason":"user_toolbar_stop"}"#.utf8), generation: generation)
        XCTAssertEqual(events.value.count, 2)
    }

    func testToolbarStopCancelsInFlightRequestsAndEmitsEvent() async throws {
        let events = LockedBox<[String]>([])
        let adapter = BrowserBridgeAdapter(policy: { BrowserPolicySnapshot(allowedOrigins: ["https://shop.example"]) },
                                           consent: Consent(answer: true, delayNs: 0, onRequest: { _ in }),
                                           requestTimeoutNs: 5_000_000_000,
                                           eventHandler: { op, _ in events.mutate { $0.append(op) } })
        let transport = Scripted()
        let generation = await adapter.attach(transport)
        async let outcome: Result<BrowserJSON, Swift.Error> = {
            do { return .success(try await adapter.perform("browser.tabs", args: obj([:]), cogletID: "c1")) }
            catch { return .failure(error) }
        }()
        try await Task.sleep(nanoseconds: 100_000_000)
        await adapter.receive(Data(#"{"type":"kill","reason":"user_toolbar_stop"}"#.utf8), generation: generation)
        let finished = await outcome
        switch finished {
        case .failure(let error): XCTAssertEqual(error as? BrowserBridgeError, .cancelled)
        case .success: XCTFail("not cancelled")
        }
        XCTAssertEqual(events.value, ["browser.stopped"])
    }

    @MainActor
    func testToolbarKillDismissesRealNativeConsentAndNeverDispatchesCommit() async throws {
        _ = NSApplication.shared
        let presenter = NativeBrowserConsentPresenter()
        let adapter = BrowserBridgeAdapter(policy: { BrowserPolicySnapshot(allowedOrigins: ["https://shop.example"]) },
                                           consent: presenter, requestTimeoutNs: 2_000_000_000)
        let transport = Scripted(), box = AdapterBox()
        transport.adapterBox = box
        transport.reply = { request in
            guard request["operation"]?.stringValue == "browser.prepare_commit" else { return [] }
            return [replyData(request["id"]?.stringValue, preparedJSON())]
        }
        let generation = await adapter.attach(transport)
        await box.set(adapter, generation)
        let result = Task { () -> Result<BrowserJSON, Swift.Error> in
            do { return .success(try await adapter.perform("browser.commit", args: commitArgs, cogletID: "c1")) }
            catch { return .failure(error) }
        }
        defer { result.cancel() }
        var shown = false
        for _ in 0..<100 {
            shown = NSApp.windows.contains { $0.identifier?.rawValue == "softmax.browser.consent" && $0.isVisible }
            if shown { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(shown, "real native confirmation must be pending before toolbar Kill")
        await adapter.receive(Data(#"{"type":"kill","reason":"user_toolbar_stop"}"#.utf8), generation: generation)
        switch await result.value {
        case .failure(let error): XCTAssertEqual(error as? BrowserBridgeError, .cancelled)
        case .success: XCTFail("toolbar Kill survived native consent")
        }
        XCTAssertFalse(transport.operations.contains("browser.commit"))
        XCTAssertFalse(NSApp.windows.contains { $0.identifier?.rawValue == "softmax.browser.consent" && $0.isVisible })
    }

    func testGuestEvalAndUnlistedOriginAreRefusedByTheAdapter() async throws {
        let (adapter, transport) = await makeAdapter(consent: true) { _, _ in [] }
        await expectCode("unsupported") { _ = try await adapter.perform("browser.eval", args: obj(["tab_id": .int(1), "script": .string("1"), "read_only": .bool(true)]), cogletID: "c") }
        await expectCode("permission_denied") { _ = try await adapter.perform("browser.open", args: obj(["url": .string("https://evil.example/")]), cogletID: "c") }
        XCTAssertTrue(transport.operations.isEmpty)
    }

    func testScreenshotPixelsStayInPrivateCacheAndResultCarriesOnlyAHandle() async throws {
        let png = try Self.makePNG(width: 8, height: 6)
        let dataURL = "data:image/png;base64," + png.base64EncodedString()
        let (adapter, _) = await makeAdapter(consent: true) { request, ok in
            guard request["operation"]?.stringValue == "browser.screenshot", let id = request["id"]?.stringValue else { return [] }
            let frame = try! obj(["type": .string("frame"), "id": .string(id), "data_url": .string(dataURL)]).serialized()
            return [frame, ok(obj([:]))]
        }
        let result = try await adapter.perform("browser.screenshot", args: obj(["tab_id": .int(1), "save_artifact": .bool(false)]), cogletID: "c1")
        XCTAssertEqual(Set(result.objectValue!.keys), ["frame_id", "sha256", "mime", "width_px", "height_px", "expires_ms"])
        XCTAssertEqual(result["width_px"], .int(8)); XCTAssertEqual(result["mime"]?.stringValue, "image/png")
        XCTAssertNil(try? result.serialized().range(of: Data("base64".utf8)))
        let frame = try await adapter.dereferenceFrame(frameID: result["frame_id"]!.stringValue!, ownerID: "c1")
        XCTAssertEqual(frame.data, png)
        await XCTAssertThrowsErrorAsync(try await adapter.dereferenceFrame(frameID: result["frame_id"]!.stringValue!, ownerID: "other"))
        await adapter.kill(reason: "runtime_kill")
        await XCTAssertThrowsErrorAsync(try await adapter.dereferenceFrame(frameID: result["frame_id"]!.stringValue!, ownerID: "c1"))
    }

    func testScreenshotDecoderRejectsMismatchedOrOversizedData() {
        XCTAssertThrowsError(try BrowserScreenshotDecoder.decode(dataURL: "data:text/html;base64,AAAA"))
        XCTAssertThrowsError(try BrowserScreenshotDecoder.decode(dataURL: "data:image/jpeg;base64," + Data(repeating: 0x89, count: 64).base64EncodedString()))
    }

    func testDownloadFromUnlistedOriginNeverReachesTheExtensionOrThePerson() async throws {
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let (adapter, transport) = await makeAdapter(consent: true, requests: requests) { _, _ in [] }
        let args = obj(["tab_id": .int(7), "nav_seq": .int(3), "summary": .string("Save"),
                        "step": obj(["kind": .string("download"), "url": .string("https://other.example/a.pdf")])])
        do {
            _ = try await adapter.perform("browser.commit", args: args, cogletID: "c1")
            XCTFail("unlisted download origin accepted")
        } catch let error as BrowserBridgeError { XCTAssertEqual(error.code, "permission_denied") }
        XCTAssertEqual(transport.operations, [])
        XCTAssertEqual(requests.value.count, 0)
    }

    func testBookmarkNeedsAnAllowedOriginAndTheCardAndADeclineHasNoEffect() async throws {
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let (adapter, transport) = await makeAdapter(consent: false, allowed: ["https://shop.example", "https://docs.example"],
                                                     requests: requests) { request, ok in
            guard request["operation"]?.stringValue == "browser.prepare_commit" else { return [] }
            return [ok(obj(["origin": .string("https://docs.example"), "target": .string("bookmark: https://docs.example/guide, titled \"Guide\""),
                            "action": .string("bookmark"), "nonce": .string("nonce-0123456789abcdef"), "nav_seq": .int(3)]))]
        }
        for (url, operations) in [("https://other.example/a", []), ("https://shop.example/a", ["browser.prepare_commit"]),
                                  ("https://docs.example/guide", ["browser.prepare_commit", "browser.prepare_commit"])] {
            let args = obj(["tab_id": .int(7), "nav_seq": .int(3), "summary": .string("Save"),
                            "step": obj(["kind": .string("bookmark"), "url": .string(url), "title": .string("Guide")])])
            do {
                _ = try await adapter.perform("browser.commit", args: args, cogletID: "c1")
                XCTFail("bookmark accepted for \(url)")
            } catch let error as BrowserBridgeError {
                XCTAssertEqual(error.code, url.contains("shop") ? "conflict" : "permission_denied")
            }
            XCTAssertEqual(transport.operations, operations)
        }
        XCTAssertEqual(requests.value.map(\.origin), ["https://docs.example"])
    }

    func testApprovedDownloadShowsTheFileOriginAndAMismatchNeverReachesThePerson() async throws {
        let allowed = ["https://shop.example", "https://files.example"]
        let args = obj(["tab_id": .int(7), "nav_seq": .int(3), "summary": .string("Save"),
                        "step": obj(["kind": .string("download"), "url": .string("https://files.example/a.pdf")])])
        for origin in allowed {
            let requests = LockedBox<[BrowserConsentRequest]>([])
            let (adapter, transport) = await makeAdapter(consent: true, allowed: allowed, requests: requests) { request, ok in
                switch request["operation"]?.stringValue {
                case "browser.prepare_commit":
                    return [ok(obj(["origin": .string(origin), "target": .string("file: https://files.example/a.pdf"),
                                    "action": .string("download"), "nonce": .string("nonce-0123456789abcdef"), "nav_seq": .int(3)]))]
                case "browser.commit":
                    return [ok(obj(["tab_id": .int(7), "nav_seq": .int(3), "url": .string("https://shop.example/page")]))]
                default: return []
                }
            }
            if origin == "https://files.example" {
                _ = try await adapter.perform("browser.commit", args: args, cogletID: "c1")
                XCTAssertEqual(transport.operations, ["browser.prepare_commit", "browser.commit"])
                XCTAssertEqual(requests.value.map(\.origin), [origin])
            } else {
                do {
                    _ = try await adapter.perform("browser.commit", args: args, cogletID: "c1")
                    XCTFail("mismatched download origin accepted")
                } catch let error as BrowserBridgeError { XCTAssertEqual(error.code, "conflict") }
                XCTAssertEqual(transport.operations, ["browser.prepare_commit"])
                XCTAssertEqual(requests.value.count, 0)
            }
        }
    }

    func testCookieListAndDeleteStepAreClosedAndNamesCannotDisguiseThemselves() throws {
        func list(_ args: [String: BrowserJSON]) throws {
            _ = try BrowserOperationPolicy.validateGuest(operation: "browser.cookies", args: obj(args))
        }
        XCTAssertNoThrow(try list(["origin": .string("https://example.com")]))
        for args: [String: BrowserJSON] in [[:], ["origin": .string("https://example.com/")], ["origin": .string("https://example.com/a")],
                                            ["origin": .string("file:///etc")], ["origin": .string("https://example.com"), "value": .bool(true)]] {
            XCTAssertThrowsError(try list(args))
        }
        func delete(_ names: [String], origin: String = "https://example.com") throws {
            _ = try BrowserOperationPolicy.validateGuest(operation: "browser.commit", args: obj([
                "tab_id": .int(1), "nav_seq": .int(2), "summary": .string("Sign out"),
                "step": obj(["kind": .string("delete_cookies"), "origin": .string(origin), "names": .array(names.map { .string($0) })])]))
        }
        XCTAssertNoThrow(try delete(["sid", "__Host-x", String(repeating: "n", count: 128)]))
        for names: [String] in [[], Array(repeating: "a", count: 9), [""], ["a b"], ["a,b"], ["a\u{202e}b"], [String(repeating: "n", count: 129)],
                      Array(repeating: String(repeating: "n", count: 100), count: 3)] {
            XCTAssertThrowsError(try delete(names), "\(names)")
        }
        XCTAssertThrowsError(try delete(["sid"], origin: "https://example.com/account"))
    }

    func testCookieListNeverCarriesAValueAndHasItsOwnCard() async throws {
        let requests = LockedBox<[BrowserConsentRequest]>([])
        func row(_ name: String, _ domain: String) -> BrowserJSON {
            obj(["name": .string(name), "domain": .string(domain), "secure": .bool(true), "http_only": .bool(true), "expires_ms": .int(5),
                 "value": .string("secret")])
        }
        let rows: [BrowserJSON] = [row("sid", "shop.example"), row("all", ".shop.example"), row("up", ".example"),
                                   row("sub", "a.shop.example"), row("b d", "shop.example"), obj(["name": .string("x")]),
                                   obj(["name": .string("y"), "domain": .string("shop.example"), "secure": .string("secret"), "http_only": .bool(true)])]
        let (adapter, transport) = await makeAdapter(consent: true, requests: requests) { request, ok in
            switch request["operation"]?.stringValue {
            case "browser.prepare_read":
                if request["args"]?["operation"]?.stringValue == "browser.cookies" {
                    XCTAssertEqual(request["args"]?["origin"]?.stringValue, "https://shop.example")
                }
                return [ok(obj([:]))]
            case "browser.cookies": return [ok(obj(["cookies": .array(rows), "truncated": .bool(false), "extra": .string("secret")]))]
            default: return Self.historyReply(request, ok)
            }
        }
        func list(_ origin: String) async throws -> BrowserJSON {
            try await adapter.perform("browser.cookies", args: obj(["origin": .string(origin)]), cogletID: "c1", taskID: "t1")
        }
        try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t1")
        _ = try await adapter.perform("browser.history", args: obj([:]), cogletID: "c1", taskID: "t1")
        await expectCode("permission_denied") { _ = try await list("https://bank.example") }
        XCTAssertEqual(requests.value.count, 1, "a site off the list never reaches the person")
        let first = try await list("https://shop.example")
        func clean(_ name: String, _ domain: String) -> BrowserJSON {
            obj(["name": .string(name), "domain": .string(domain), "secure": .bool(true), "http_only": .bool(true), "expires_ms": .int(5)])
        }
        XCTAssertEqual(first, obj(["cookies": .array([clean("sid", "shop.example"), clean("all", ".shop.example")]), "truncated": .bool(false)]))
        _ = try await list("https://shop.example")
        XCTAssertEqual(requests.value.map(\.action), ["search your browsing history", "list your cookies"], "one card for each kind of data")
        XCTAssertEqual(transport.operations.filter { $0 == "browser.cookies" }.count, 2)
    }

    func testCookieApprovalEndsWithItsTaskAndWithStopAndDoesNotCoverHistory() async throws {
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let (adapter, _) = await makeAdapter(consent: true, requests: requests) { request, ok in
            guard request["operation"]?.stringValue == "browser.cookies" else { return Self.historyReply(request, ok) }
            return [ok(obj(["cookies": .array([]), "truncated": .bool(false)]))]
        }
        func list(_ task: String) async throws {
            _ = try await adapter.perform("browser.cookies", args: obj(["origin": .string("https://shop.example")]), cogletID: "c1", taskID: task)
        }
        try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t1")
        try await list("t1")
        _ = try await adapter.perform("browser.history", args: obj([:]), cogletID: "c1", taskID: "t1")
        XCTAssertEqual(requests.value.map(\.action), ["list your cookies", "search your browsing history"])
        await adapter.kill(reason: "user_toolbar_stop")
        try await list("t1")
        XCTAssertEqual(requests.value.count, 3, "Stop ended the approval")
        await adapter.endTask(cogletID: "c1", taskID: "t1")
        await expectCode("unavailable") { try await list("t1") }
        try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t2")
        try await list("t2")
        XCTAssertEqual(requests.value.count, 4, "another task asks again")
    }

    func testDeclinedCookieCardsHaveNoEffect() async throws {
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let (adapter, transport) = await makeAdapter(consent: false, requests: requests) { request, ok in
            guard request["operation"]?.stringValue == "browser.prepare_commit" else { return [ok(obj([:]))] }
            return [ok(obj(["origin": .string("https://shop.example"), "target": .string("cookies: sid"), "action": .string("delete cookies"),
                            "nonce": .string("nonce-0123456789abcdef"), "nav_seq": .int(3)]))]
        }
        let origin = BrowserJSON.string("https://shop.example")
        try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t1")
        for _ in 0..<2 {
            await expectCode("permission_denied") {
                _ = try await adapter.perform("browser.cookies", args: obj(["origin": origin]), cogletID: "c1", taskID: "t1")
            }
        }
        XCTAssertEqual(requests.value.count, 1, "a no holds for the task")
        await expectCode("permission_denied") {
            _ = try await adapter.perform("browser.commit", args: obj([
                "tab_id": .int(7), "nav_seq": .int(3), "summary": .string("Sign out"),
                "step": obj(["kind": .string("delete_cookies"), "origin": origin, "names": .array([.string("sid")])])]), cogletID: "c1", taskID: "t1")
        }
        XCTAssertEqual(requests.value.count, 2)
        XCTAssertTrue(Set(transport.operations).isDisjoint(with: ["browser.cookies", "browser.commit"]))
    }

    func testDeletingCookiesNeedsAnAllowedOriginAndACardEachTime() async throws {
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let (adapter, transport) = await makeAdapter(consent: true, requests: requests) { request, ok in
            switch request["operation"]?.stringValue {
            case "browser.prepare_commit":
                return [ok(obj(["origin": .string("https://shop.example"), "target": .string("cookies: sid"), "action": .string("delete cookies"),
                                "nonce": .string("nonce-0123456789abcdef"), "nav_seq": .int(3)]))]
            case "browser.commit": return [ok(obj(["tab_id": .int(7), "nav_seq": .int(3), "url": .string("https://shop.example/")]))]
            default: return []
            }
        }
        func delete(_ origin: String) async throws {
            _ = try await adapter.perform("browser.commit", args: obj([
                "tab_id": .int(7), "nav_seq": .int(3), "summary": .string("Sign out"),
                "step": obj(["kind": .string("delete_cookies"), "origin": .string(origin), "names": .array([.string("sid")])])]), cogletID: "c1")
        }
        await expectCode("permission_denied") { try await delete("https://bank.example") }
        XCTAssertEqual(transport.operations, [])
        try await delete("https://shop.example")
        try await delete("https://shop.example")
        XCTAssertEqual(requests.value.map(\.target), ["cookies: sid", "cookies: sid"])
        XCTAssertEqual(requests.value.map(\.coversTask), [false, false])
    }

    private static func visits(_ urls: String...) -> BrowserJSON {
        obj(["visits": .array(urls.map { obj(["url": .string($0), "title": .string("T"), "last_visit_ms": .int(1)]) }), "truncated": .bool(false)])
    }
    private static let historyReply: @Sendable (BrowserJSON, (BrowserJSON) -> Data) -> [Data] = { request, ok in
        request["operation"]?.stringValue == "browser.history" ? [ok(BrowserBridgeProtocolTests.visits("https://shop.example/a"))] : [ok(obj([:]))]
    }

    func testHistoryCardCoversOneTaskAndEndsWithItAndWithStop() async throws {
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let (adapter, transport) = await makeAdapter(consent: true, requests: requests, script: Self.historyReply)
        func search(_ task: String) async throws -> BrowserJSON {
            try await adapter.perform("browser.history", args: obj(["query": .string("a")]), cogletID: "c1", taskID: task)
        }
        await expectCode("unavailable") { _ = try await search("t1") }
        XCTAssertEqual(requests.value.count, 0)
        try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t1")
        let first = try await search("t1")
        XCTAssertEqual(first, Self.visits("https://shop.example/a"))
        _ = try await search("t1")
        XCTAssertEqual(requests.value.count, 1, "one card for the task")
        XCTAssertEqual(requests.value.first?.coversTask, true)
        XCTAssertEqual(requests.value.first?.target, "https://shop.example")
        XCTAssertEqual(transport.operations, ["task.begin", "browser.prepare_read", "browser.history", "browser.history"])
        await expectCode("unavailable") {
            _ = try await adapter.perform("browser.history", args: obj([:]), cogletID: "c2", taskID: "t1")
        }
        try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t2")
        await expectCode("unavailable") { _ = try await search("t1") }
        _ = try await search("t2")
        XCTAssertEqual(requests.value.count, 2, "another task asks again")
        await adapter.kill(reason: "user_toolbar_stop")
        _ = try await search("t2")
        XCTAssertEqual(requests.value.count, 3, "Stop ended the approval")
    }

    func testDeclinedHistoryReadsNothingAndIsNotAskedAgainInTheTask() async throws {
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let (adapter, transport) = await makeAdapter(consent: false, requests: requests, script: Self.historyReply)
        try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t1")
        for _ in 0..<2 {
            await expectCode("permission_denied") {
                _ = try await adapter.perform("browser.history", args: obj([:]), cogletID: "c1", taskID: "t1")
            }
        }
        XCTAssertEqual(requests.value.count, 1)
        XCTAssertFalse(transport.operations.contains("browser.history"))
    }

    func testStopDuringTheHistoryCardWinsOverALateApproval() async throws {
        let entered = expectation(description: "card")
        let (adapter, transport) = await makeAdapter(consent: true, delayNs: 300_000_000, requests: .init([]), script: { request, ok in
            if request["operation"]?.stringValue == "browser.prepare_read" { entered.fulfill() }
            return Self.historyReply(request, ok)
        })
        try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t1")
        let searching = Task { try await adapter.perform("browser.history", args: obj([:]), cogletID: "c1", taskID: "t1") }
        await fulfillment(of: [entered], timeout: 2)
        try await Task.sleep(nanoseconds: 100_000_000)
        await adapter.kill(reason: "user_toolbar_stop")
        await expectCode("cancelled") { _ = try await searching.value }
        XCTAssertFalse(transport.operations.contains("browser.history"))
    }

    func testHistoryAsksAgainWhenASiteIsAddedAndDropsOtherSitesFromTheResult() async throws {
        let allowed = LockedBox<[String]>(["https://shop.example"])
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let answer = LockedBox<BrowserJSON>(Self.visits("https://shop.example/a"))
        let adapter = BrowserBridgeAdapter(policy: { BrowserPolicySnapshot(allowedOrigins: allowed.value + ["https://blocked.example"], blockedOrigins: ["https://blocked.example"]) },
                                           consent: Consent(answer: true, delayNs: 0, onRequest: { r in requests.mutate { $0.append(r) } }),
                                           requestTimeoutNs: 2_000_000_000)
        let transport = Scripted(), box = AdapterBox()
        transport.adapterBox = box
        transport.reply = { request in
            let id = request["id"]?.stringValue
            return [replyData(id, request["operation"]?.stringValue == "browser.history" ? answer.value : obj([:]))]
        }
        let generation = await adapter.attach(transport)
        await box.set(adapter, generation)
        try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t1")
        @discardableResult func search() async throws -> BrowserJSON {
            try await adapter.perform("browser.history", args: obj([:]), cogletID: "c1", taskID: "t1")
        }
        try await search()
        allowed.mutate { $0.append("https://bank.example") }
        try await search()
        XCTAssertEqual(requests.value.map(\.target), ["https://shop.example", "https://shop.example, https://bank.example"])
        allowed.mutate { $0.removeLast() }
        try await search()
        XCTAssertEqual(requests.value.count, 2, "fewer sites need no new card")
        answer.mutate { $0 = Self.visits("https://bank.example/", "https://blocked.example/", "https://shop.example/a?token=1",
                                         "https://shop.example/#x", "https://shop.example/b") }
        let kept = try await search()
        XCTAssertEqual(kept, Self.visits("https://shop.example/b"))
    }

    func testSiteRulesInBothModes() throws {
        let name = "browser-sites-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let store = BrowserPolicyStore(defaults: defaults)
        XCTAssertFalse(BrowserPolicySnapshot().admits("https://a.example"), "an empty rule allows nothing")
        XCTAssertTrue(store.addAllowedOrigin(" shop.example "))
        XCTAssertEqual(store.allowedOrigins, ["https://shop.example"])
        XCTAssertTrue(store.addBlockedOrigin("*.bank.example"))
        XCTAssertEqual(store.blockedOrigins, ["https://bank.example"])
        XCTAssertEqual(BrowserOrigin.typed("http://192.168.1.1:8080/a"), "http://192.168.1.1:8080")
        for text in ["", "a b.example", "*", "a.*.example", "300.1.1.1", "1.2.3", "file:///etc/passwd", "https://me:pw@a.example"] {
            XCTAssertFalse(store.addBlockedOrigin(text), text)
        }
        XCTAssertTrue(store.wholeTasks)
        store.wholeTasks = false
        XCTAssertFalse(BrowserPolicyStore(defaults: defaults).wholeTasks)
        let every = store.snapshot()
        XCTAssertTrue(every.admits("https://a.example"))
        store.onlyChosenSites = true
        let chosen = store.snapshot()
        XCTAssertNotEqual(every, chosen, "a pending approval must notice the switch")
        XCTAssertThrowsError(try store.dispatch(ifCurrent: every) { XCTFail("sent under the old rule") })
        XCTAssertFalse(chosen.admits("https://a.example"))
        XCTAssertTrue(chosen.admits("https://shop.example"))
        for site in ["https://bank.example", "http://bank.example", "https://www.bank.example", "https://bank.example:8443", "https://bank.example."] {
            XCTAssertFalse(every.admits(site), site)
        }
        XCTAssertTrue(every.admits("https://notbank.example"))
        store.removeBlockedOrigin("https://bank.example")
        XCTAssertTrue(store.addAllowedOrigin("bank.example"))
        XCTAssertTrue(store.snapshot().admits("https://bank.example"))
        store.blockedOrigins = (0..<BrowserLimits.maxOriginsPerList).map { "https://s\($0).example" }
        XCTAssertFalse(store.addBlockedOrigin("one-more.example"), "the extension would never hear about it")
        XCTAssertTrue(store.addBlockedOrigin("s0.example"))
    }

    func testReadingCardCoversEverySiteAndAsksAgainOnlyWhenTheRuleWidens() async throws {
        let policy = LockedBox(BrowserPolicySnapshot(allSites: true, blockedOrigins: ["https://bank.example"]))
        let requests = LockedBox<[BrowserConsentRequest]>([])
        let adapter = BrowserBridgeAdapter(policy: { policy.value },
                                           consent: Consent(answer: true, delayNs: 0, onRequest: { r in requests.mutate { $0.append(r) } }),
                                           requestTimeoutNs: 2_000_000_000)
        let transport = Scripted(), box = AdapterBox()
        transport.adapterBox = box
        transport.reply = { request in
            let history = request["operation"]?.stringValue == "browser.history"
            return [replyData(request["id"]?.stringValue, history ? Self.visits("https://any.example/a", "https://www.bank.example/b") : obj([:]))]
        }
        let generation = await adapter.attach(transport)
        await box.set(adapter, generation)
        try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t1")
        func search() async throws -> BrowserJSON {
            try await adapter.perform("browser.history", args: obj([:]), cogletID: "c1", taskID: "t1")
        }
        let first = try await search()
        XCTAssertEqual(first, Self.visits("https://any.example/a"))
        XCTAssertEqual(requests.value.map(\.origin), ["every site you allowed in Chrome"])
        XCTAssertEqual(requests.value.map(\.target), ["every site you allowed in Chrome, except https://bank.example"])
        // Narrower rules stay inside what the card said.
        policy.mutate { $0.blockedOrigins.append("https://more.example") }
        _ = try await search()
        policy.mutate { $0.allSites = false; $0.allowedOrigins = ["https://any.example"] }
        _ = try await search()
        XCTAssertEqual(requests.value.count, 1)
        policy.mutate { $0.blockedOrigins = [] }
        _ = try await search()
        XCTAssertEqual(requests.value.count, 2, "a site was unblocked after the card")
        policy.mutate { $0.allSites = true }
        _ = try await search()
        XCTAssertEqual(requests.value.count, 3, "every site is more than the second card said")
    }

    func testHistoryAnswerAfterTheRequestExpiredStillCoversTheTask() async throws {
        for consent in [false, true] {
            let requests = LockedBox<[BrowserConsentRequest]>([])
            let (adapter, transport) = await makeAdapter(consent: consent, requests: requests, script: Self.historyReply)
            try await adapter.beginTask(cogletID: "c1", label: nil, taskID: "t1")
            // Current when the card opens, expired once the person answers.
            let expired: @Sendable () -> Bool = { requests.value.isEmpty }
            await expectCode(consent ? "cancelled" : "permission_denied") {
                _ = try await adapter.perform("browser.history", args: obj([:]), cogletID: "c1", taskID: "t1", authorized: expired)
            }
            XCTAssertFalse(transport.operations.contains("browser.history"))
            if consent {
                _ = try await adapter.perform("browser.history", args: obj([:]), cogletID: "c1", taskID: "t1")
            } else {
                await expectCode("permission_denied") {
                    _ = try await adapter.perform("browser.history", args: obj([:]), cogletID: "c1", taskID: "t1")
                }
            }
            XCTAssertEqual(requests.value.count, 1, "the person is asked once")
        }
    }

    func testUploadPathsAreConfinedToAuthorizedRoots() async throws {
        let (adapter, _) = await makeAdapter(consent: true) { _, _ in [] }
        let upload = obj(["tab_id": .int(7), "nav_seq": .int(3), "summary": .string("Upload"),
                          "step": obj(["kind": .string("upload"), "ref": .string("e1"), "path": .string("/etc/passwd")])])
        await expectCode("permission_denied") { _ = try await adapter.perform("browser.commit", args: upload, cogletID: "c1") }
    }

    // MARK: helpers

    static func makePNG(width: Int, height: Int) throws -> Data {
        let space = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
              let image = ctx.makeImage() else { throw BrowserBridgeError.internalError("png") }
        let out = NSMutableData()
        let dest = CGImageDestinationCreateWithData(out, UTType.png.identifier as CFString, 1, nil)!
        CGImageDestinationAddImage(dest, image, nil)
        guard CGImageDestinationFinalize(dest) else { throw BrowserBridgeError.internalError("png") }
        return out as Data
    }
}

private let commitArgs: BrowserJSON = obj([
    "tab_id": .int(7), "nav_seq": .int(3), "summary": .string("Buy it"),
    "step": obj(["kind": .string("submit"), "ref": .string("e9")])
])

private func preparedJSON(nav: Int64 = 3) -> BrowserJSON {
    obj(["origin": .string("https://shop.example"), "target": .string("button “Pay now”"), "action": .string("submit form"),
         "nonce": .string("nonce-0123456789abcdef"), "nav_seq": .int(nav)])
}

private func replyData(_ id: String?, _ result: BrowserJSON) -> Data {
    // swiftlint:disable:next force_try
    try! obj(["id": .string(id ?? ""), "result": result]).serialized()
}

private func expectCode(_ code: String, file: StaticString = #filePath, line: UInt = #line,
                        _ body: () async throws -> Void) async {
    do {
        try await body()
        XCTFail("expected \(code)", file: file, line: line)
    } catch {
        XCTAssertEqual((error as? BrowserBridgeError)?.code, code, file: file, line: line)
    }
}

final class LockedBox<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Value
    init(_ value: Value) { stored = value }
    var value: Value { lock.withLock { stored } }
    func mutate(_ body: (inout Value) -> Void) { lock.withLock { body(&stored) } }
}

private func XCTAssertThrowsErrorAsync<T>(_ expression: @autoclosure () async throws -> T, file: StaticString = #filePath, line: UInt = #line) async {
    do { _ = try await expression(); XCTFail("expected error", file: file, line: line) } catch {}
}

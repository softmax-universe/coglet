import Foundation
import XCTest
import CogletSurface
import CogletTypes
import SoftmaxCore
@testable import SoftmaxRuntime

/// Provisioning / routing / event-shape / result-mapping units for the S4a runtime
/// path. No browser, extension or helper process is involved.
final class RuntimeBrowserSurfaceUnitTests: XCTestCase {
    private static var catalogDirectory: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("../../spec/catalogs")
    }
    private func catalogJSON() throws -> String {
        try String(contentsOf: Self.catalogDirectory.appendingPathComponent("browser.catalog.v1.json"), encoding: .utf8)
    }
    private func config(names: [String], profile: String? = "surface-0.2", pin: String = BrowserSurfaceProvisioning.catalogPin,
                        catalog: Bool = true, resources: [String] = []) throws -> Data {
        var setup: [String: Any] = ["manifest": ["id": "browser-coglet", "subscriptions": names.filter { $0 == "browser.navigated" || $0 == "browser.stopped" },
            "required_capabilities": names.filter { $0 != "browser.navigated" && $0 != "browser.stopped" }, "exclusive_outputs": resources]]
        if let profile { setup["contract_profile"] = profile }
        var root: [String: Any] = ["setup": setup, "wal": "/tmp/x.wal"]
        if catalog { root["trusted_extension_catalog"] = ["json": try catalogJSON(), "sha256": pin] }
        return try JSONSerialization.data(withJSONObject: root)
    }

    func testPinMatchesShippedCatalogAndSidecar() throws {
        let pinFile = try String(contentsOf: Self.catalogDirectory.appendingPathComponent("browser.catalog.v1.sha256"), encoding: .utf8)
        XCTAssertEqual(pinFile.trimmingCharacters(in: .whitespacesAndNewlines), BrowserSurfaceProvisioning.catalogPin)
        XCTAssertNoThrow(try TrustedExtensionCatalog(json: Array(try catalogJSON().utf8), sha256: BrowserSurfaceProvisioning.catalogPin, contractProfile: .surface02))
    }

    func testManifestSelectsOperationsAndNeverInfersSensitiveOrEval() throws {
        let p = try BrowserSurfaceProvisioning(configuration: config(names: ["browser.tabs", "browser.open", "browser.snapshot", "browser.stopped"]))
        XCTAssertEqual(Set(p.operations.map(\.name)), ["speech.start", "speech.end", "browser.tabs", "browser.open", "browser.snapshot", "browser.stopped"])
        XCTAssertFalse(p.operationNames.contains("browser.commit"), "browser.sensitive is never inferred from the catalog")
        XCTAssertFalse(BrowserSurfaceProvisioning.qualifiedOperations.contains("browser.eval"))
        XCTAssertThrowsError(try BrowserSurfaceProvisioning(configuration: config(names: ["browser.eval"])))
        XCTAssertThrowsError(try BrowserSurfaceProvisioning(configuration: config(names: ["softmax.app.state"])), "catalogs are alternatives")
        XCTAssertTrue(BrowserSurfaceProvisioning.selects(configuration: try config(names: ["browser.tabs"])))
    }

    func testProvisioningFailsClosedOnPinProfileAndShape() throws {
        XCTAssertThrowsError(try BrowserSurfaceProvisioning(configuration: config(names: ["browser.open"], pin: String(repeating: "0", count: 64))))
        XCTAssertThrowsError(try BrowserSurfaceProvisioning(configuration: config(names: ["browser.open"], profile: "surface-0.1")))
        XCTAssertThrowsError(try BrowserSurfaceProvisioning(configuration: config(names: ["browser.open"], profile: nil)))
        XCTAssertThrowsError(try BrowserSurfaceProvisioning(configuration: config(names: ["browser.open"], catalog: false)))
        XCTAssertFalse(BrowserSurfaceProvisioning.selects(configuration: try config(names: ["browser.open"], catalog: false)))
    }

    func testRuntimeSelectionDispatchesByPinAndRequiresBrowserMailbox() throws {
        let p = try RuntimeSurfaceProvision(configuration: config(names: ["browser.open"]))
        XCTAssertTrue(p.enablesBrowser); XCTAssertFalse(p.enablesApp)
        XCTAssertEqual(p.profile, .surface02)
    }

    func testRuntimeBackendRoutesBrowserOnlyToBrowserBackend() throws {
        let clock: @Sendable () -> UInt64 = { 1_000 }
        let mailbox = BrowserSurfaceMailbox(clock: clock)
        try mailbox.activate(incarnation: 1, epoch: 3, grant: BrowserSurfaceGrant(owner: "o", operations: ["browser.snapshot"], expires: 10_000_000))
        let sink = PendingFaceSink(output: RuntimeFaceOutput { })
        let routed = RuntimeSurfaceBackend(face: sink, mailbox: nil, browser: mailbox)
        let action: CBORValue = .map([.init("coglet", .text("o")), .init("capability", .text("browser.snapshot")), .init("id", .text(String(repeating: "a", count: 32))),
            .init("deadline", .unsigned(5_000_000)), .init("args", .map([.init("tab_id", .unsigned(1)), .init("max_nodes", .unsigned(64))]))])
        XCTAssertNoThrow(try routed.preflight(action: action, now: 1_000))
        XCTAssertNil(try routed.begin(action: action, epoch: 3, now: 1_000), "browser actions stay pending until the native receipt")
        XCTAssertEqual(mailbox.nextRunnable()?.command.operation, "browser.snapshot")
        XCTAssertTrue(sink.actions.isEmpty, "browser actions NEVER enter RuntimeAction speech/Face decoding")
        let eval: CBORValue = .map([.init("coglet", .text("o")), .init("capability", .text("browser.eval"))])
        XCTAssertThrowsError(try routed.preflight(action: eval, now: 1_000)) { XCTAssertEqual(($0 as? NativeSurfaceError)?.code, "permission_denied") }
        let without = RuntimeSurfaceBackend(face: sink, mailbox: nil)
        XCTAssertThrowsError(try without.preflight(action: action, now: 1_000)) { XCTAssertEqual(($0 as? NativeSurfaceError)?.code, "unavailable") }
        XCTAssertThrowsError(try without.read(operation: "browser.tabs", args: .map([]), owner: "o", now: 1_000))
    }

    func testTabsReadIsAPublishedCopyNeverALiveExtensionCall() throws {
        let mailbox = BrowserSurfaceMailbox(clock: { 1_000 })
        try mailbox.activate(incarnation: 1, epoch: 3, grant: BrowserSurfaceGrant(owner: "o", operations: ["browser.tabs"], expires: 10_000_000))
        let backend = BrowserSurfaceBackend(mailbox: mailbox)
        XCTAssertThrowsError(try backend.read(operation: "browser.tabs", args: .map([]), owner: "o", now: 1_000)) { XCTAssertEqual(($0 as? NativeSurfaceError)?.code, "unavailable") }
        let tabs: CBORValue = .map([.init("connected", .boolean(true)), .init("browser", .text("Chrome")), .init("tabs", .array([]))])
        let refresh = try XCTUnwrap(mailbox.nextTabsRefresh(), "miss reserves an asynchronous native read")
        mailbox.finishTabsRefresh(refresh, bytes: try CBORCodec.encodeProfile(tabs))
        let cached = try backend.read(operation: "browser.tabs", args: .map([]), owner: "o", now: 1_000)
        // CBOR maps are unordered; decoding yields canonical wire-key order.
        XCTAssertEqual(try CBORCodec.encodeProfile(cached), try CBORCodec.encodeProfile(tabs))
        XCTAssertThrowsError(try backend.read(operation: "browser.tabs", args: .map([]), owner: "foreign", now: 1_000)) {
            XCTAssertEqual(($0 as? NativeSurfaceError)?.code, "permission_denied")
        }
        mailbox.observe(operation: "browser.stopped", payload: [0xa0])
        XCTAssertThrowsError(try backend.read(operation: "browser.tabs", args: .map([]), owner: "o", now: 1_000)) {
            XCTAssertEqual(($0 as? NativeSurfaceError)?.code, "permission_denied")
        }
        XCTAssertThrowsError(try backend.read(operation: "browser.snapshot", args: .map([]), owner: "o", now: 1_000))
    }

    func testReceiptMappingKeepsOutcomesInsideTheWireErrorSet() throws {
        XCTAssertEqual(code(BrowserSurfaceBackend.result(.failed(code: "unsupported"), operation: "browser.keep")), "unavailable")
        XCTAssertEqual(code(BrowserSurfaceBackend.result(.failed(code: "weird"), operation: "browser.keep")), "internal")
        XCTAssertEqual(code(BrowserSurfaceBackend.result(.failed(code: "permission_denied"), operation: "browser.keep")), "permission_denied")
        XCTAssertEqual(code(BrowserSurfaceBackend.result(.succeeded([0xff]), operation: "browser.keep")), "internal", "undecodable adapter bytes are a failed action, not a protocol error")
        if case .cancelled = BrowserSurfaceBackend.result(.cancelled, operation: "browser.keep") {} else { XCTFail("cancelled must stay distinct") }
        let ok = try CBORCodec.encodeProfile(.map([]))
        if case .succeeded(let value) = BrowserSurfaceBackend.result(.succeeded(ok), operation: "browser.keep") { XCTAssertEqual(value, .map([])) } else { XCTFail() }
    }
    func testBatchReceiptPreservesOptionalReasonThroughNativeMapping() throws {
        let snapshot: CBORValue = .map([
            .init("tab_id", .unsigned(1)), .init("nav_seq", .unsigned(2)),
            .init("url", .text("https://example.com/")), .init("title", .text("Page")),
            .init("truncated", .boolean(false)), .init("nodes", .array([]))])
        let reasons: [String?] = [nil, "conflict", "permission_denied", "invalid_argument",
            "not_found", "deadline_exceeded", "unsupported", "unavailable", "internal", "future_code"]
        for reason in reasons {
            var entries: [CBORMapEntry] = [
                .init("tab_id", .unsigned(1)), .init("nav_seq", .unsigned(2)),
                .init("completed", .unsigned(1)), .init("stop", .text("error")),
                .init("snapshot", snapshot)]
            if let reason { entries.append(.init("reason", .text(reason))) }
            let bytes = try CBORCodec.encodeProfile(.map(entries))
            guard case .succeeded(let value) = BrowserSurfaceBackend.result(.succeeded(bytes), operation: "browser.batch") else {
                XCTFail("valid batch receipt rejected: \(reason ?? "absent")"); continue
            }
            XCTAssertEqual(value["reason"], reason.map { CBORValue.text($0) })
            XCTAssertEqual(value["completed"], .unsigned(1))
        }
    }

    private func code(_ result: NativeSurfaceResult) -> String? { if case .failed(let error) = result { return error.code } else { return nil } }

    func testExtensionEventsMustMatchClosedRecordsBeforePublication() {
        func ev(_ op: String, _ entries: [(String, CBORValue)]) -> Bool {
            BrowserSurfaceConnection.conforms(operation: op, .map(entries.map { CBORMapEntry($0.0, $0.1) }))
        }
        XCTAssertTrue(ev("browser.navigated", [("tab_id", .unsigned(1)), ("nav_seq", .unsigned(2)), ("url", .text("https://example.com/"))]))
        XCTAssertFalse(ev("browser.navigated", [("tab_id", .unsigned(1)), ("nav_seq", .unsigned(2)), ("url", .text("javascript:alert(1)"))]))
        XCTAssertFalse(ev("browser.navigated", [("tab_id", .unsigned(1)), ("nav_seq", .unsigned(2)), ("url", .text("https://a")), ("extra", .null)]))
        XCTAssertFalse(ev("browser.navigated", [("tab_id", .text("1")), ("nav_seq", .unsigned(2)), ("url", .text("https://a"))]))
        XCTAssertTrue(ev("browser.stopped", [("reason", .text("user_toolbar_stop"))]))
        XCTAssertTrue(ev("browser.stopped", [("reason", .text("extension_disconnected"))]))
        XCTAssertFalse(ev("browser.stopped", [("reason", .text("runtime_kill"))]))
        XCTAssertFalse(ev("browser.eval", [("reason", .text("user_toolbar_stop"))]))
        XCTAssertFalse(BrowserSurfaceConnection.conforms(operation: "browser.stopped", .text("x")))
    }
}

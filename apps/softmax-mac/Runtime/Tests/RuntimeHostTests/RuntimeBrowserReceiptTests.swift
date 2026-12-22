import Foundation
import XCTest
import CogletSurface
import CogletTypes
import SoftmaxCore
import SoftmaxBrowserKit
@testable import SoftmaxBrowser
@testable import SoftmaxRuntime

private final class BrowserReceiptStore: SurfaceLedgerStore {
    private var bytes: [UInt8] = [0xa0]
    func load() throws -> [UInt8] { bytes }
    func save(_ bytes: [UInt8]) throws { self.bytes = bytes }
}

final class RuntimeBrowserReceiptTests: XCTestCase {
    private var repository: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }
    private func record(_ entries: [(String, CBORValue)]) -> CBORValue { .map(entries.map { CBORMapEntry($0.0, $0.1) }) }

    func testActualExecutorUnicodeVectorsAndMalformedReceiptsDoNotDisconnectSession() throws {
        let json = try Data(contentsOf: repository.appendingPathComponent("apps/softmax-mac/Tests/BrowserExtensionFixtures/unicode-snapshots.json"))
        guard case .array(let rows) = try BrowserJSON.parse(json, maxBytes: 100_000) else { return XCTFail("missing vectors") }
        XCTAssertEqual(rows.count, 5)
        var values = try rows.map { try XCTUnwrap(BrowserBridgeAdapter.cbor(from: XCTUnwrap($0["snapshot"]))) }
        // A faulty extension can still send bad lengths or shapes. Isolate these
        // as failed operations before SDK output validation, then admit a new act.
        values.append(record([("tab_id", .unsigned(1)), ("nav_seq", .unsigned(0)), ("url", .text("https://example.com/")),
            ("title", .text(String(repeating: "é", count: 256))), ("nodes", .array([])), ("truncated", .boolean(false))]))
        values.append(.map([]))
        values.append(values[0])
        let owner = "coglet:" + String(repeating: "b", count: 64), cid = String(repeating: "1", count: 32)
        let catalogData = try Data(contentsOf: repository.appendingPathComponent("apps/softmax-mac/Resources/Catalogs/browser.catalog.v1.json"))
        let catalog = try TrustedExtensionCatalog(json: Array(catalogData), sha256: BrowserSurfaceProvisioning.catalogPin, contractProfile: .surface02)
        let operations = catalog.operations.filter { $0.name == "browser.snapshot" }
        let grant = EffectiveSurfaceGrant(coglet: owner, operations: ["browser.snapshot"], resources: [], expires: 10_000_000)
        let mailbox = BrowserSurfaceMailbox(clock: { 1_000 })
        let backend = BrowserSurfaceBackend(mailbox: mailbox)
        let session = try SurfaceSession(identity: "surface:" + String(repeating: "a", count: 64), boundCoglets: [owner],
            operations: operations, store: BrowserReceiptStore(), backend: backend, contractProfile: .surface02,
            trustedCatalog: catalog, initialGrants: [grant], clock: { 1_000 }, correlation: { cid })
        try session.start(); _ = session.drain()
        try session.receive(SurfaceWire.encode(record([("type", .text("hello_reply")), ("body", record([
            ("selection", record([("version", .text("0.2"))])), ("correlation_id", .text(cid))]))]), from: .runtime, contractProfile: .surface02))
        _ = session.drain()
        try mailbox.activate(incarnation: 1, epoch: session.grantEpoch,
            grant: BrowserSurfaceGrant(owner: owner, operations: ["browser.snapshot"], expires: 10_000_000))
        for (index, value) in values.enumerated() {
            let id = String(format: "%032x", index + 2)
            let action = record([("id", .text(id)), ("coglet", .text(owner)), ("capability", .text("browser.snapshot")),
                ("args", record([("tab_id", .unsigned(1)), ("max_nodes", .unsigned(32))])),
                ("deadline", .unsigned(1_000_000)), ("correlation_id", .text(cid))])
            try session.receive(SurfaceWire.encode(record([("type", .text("act")), ("body", record([
                ("grant_epoch", .unsigned(session.grantEpoch)), ("action", action)]))]), from: .runtime, contractProfile: .surface02))
            _ = session.drain()
            let command = try XCTUnwrap(mailbox.nextRunnable()?.command)
            mailbox.finish(command, .succeeded(try CBORCodec.encodeProfile(value)))
            XCTAssertNoThrow(try backend.reconcile(session))
            let frames = try session.drain().map { try SurfaceWire.decode($0, from: .surface, contractProfile: .surface02) }
            XCTAssertEqual(frames.last?["body"]?["payload"]?["status"], .text(index < 5 || index == 7 ? "succeeded" : "failed"))
            if index == 5 || index == 6 { XCTAssertEqual(frames.last?["body"]?["payload"]?["error"]?["code"], .text("internal")) }
        }
        XCTAssertFalse(session.isKilled)
        // Successful repeated admission after malformed receipts demonstrates the
        // SDK session stayed connected; it did not merely avoid throwing locally.
    }
}

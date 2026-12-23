import Foundation
import XCTest
import CogletSurface
import CogletTypes
import SoftmaxCore
@testable import SoftmaxRuntime
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif
private func installedRecord(_ fields: [(String, CBORValue)]) -> CBORValue {
    .map(fields.map { CBORMapEntry($0.0, $0.1) })
}
private final class InstalledStreamStore: SurfaceLedgerStore {
    var bytes: [UInt8] = [0xa0]
    var failSave = false
    var beforeSave: (() -> Void)?
    func load() throws -> [UInt8] { bytes }
    func save(_ bytes: [UInt8]) throws {
        beforeSave?()
        if failSave { throw SurfaceFailure.exhausted }
        self.bytes = bytes
    }
}
private final class InstalledStreamClock: @unchecked Sendable {
    private let lock = NSLock()
    private var value: UInt64 = 1_000
    private var remainingReads: Int?
    func now() -> UInt64 {
        lock.lock(); defer { lock.unlock() }
        if let remainingReads {
            if remainingReads == 1 { value = 2_000_000; self.remainingReads = nil }
            else { self.remainingReads = remainingReads - 1 }
        }
        return value
    }
    func set(_ value: UInt64) { lock.lock(); defer { lock.unlock() }; self.value = value }
    func expireAfterReads(_ count: Int) { lock.lock(); defer { lock.unlock() }; remainingReads = count }
}
private final class InstalledWakeCount: @unchecked Sendable {
    private let lock = NSLock(); private var count = 0
    func wake() { lock.lock(); defer { lock.unlock() }; count += 1 }
    var value: Int { lock.lock(); defer { lock.unlock() }; return count }
}
private final class InstalledStreamFixture {
    let owner = "coglet:" + String(repeating: "b", count: 64)
    let transport: SurfaceSocketTransport
    let peer: Int32
    let clock = InstalledStreamClock()
    let store: InstalledStreamStore
    let mailbox: BrowserSurfaceMailbox
    let originalFences = InstalledWakeCount()
    var stream: InstalledBrowserSurfaceStream?
    var decoder = SurfaceFrameDecoder()
    var epoch: UInt64 = 0
    var grantedBytes: [UInt8] = []
    let catalog: TrustedExtensionCatalog
    init(store: InstalledStreamStore = InstalledStreamStore()) throws {
        self.store = store
        var pair: [Int32] = [-1, -1]
#if canImport(Darwin)
        let result = socketpair(AF_UNIX, SOCK_STREAM, 0, &pair)
#else
        let result = socketpair(AF_UNIX, Int32(SOCK_STREAM.rawValue), 0, &pair)
#endif
        guard result == 0 else { throw SurfaceFailure.system(errno) }
        do {
            transport = try SurfaceSocketTransport(authenticatedDescriptor: pair[0], runtimeUID: getuid(), contractProfile: .surface02)
            guard fcntl(pair[1], F_SETFL, O_NONBLOCK) == 0 else { throw SurfaceFailure.system(errno) }
            peer = pair[1]
        } catch { _ = close(pair[0]); _ = close(pair[1]); throw error }
        let clock = self.clock
        let originalFences = self.originalFences
        mailbox = BrowserSurfaceMailbox(originalOwnerFence: { originalFences.wake() }, clock: { clock.now() })
        let directory = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("../../spec/catalogs")
        catalog = try TrustedExtensionCatalog(json: Array(Data(contentsOf: directory.appendingPathComponent("browser.catalog.v1.json"))),
            sha256: BrowserSurfaceProvisioning.catalogPin, contractProfile: .surface02)
    }
    deinit { stream?.close(); transport.close(); _ = close(peer) }
    func construct(names: Set<String> = InstalledBrowserSurfaceStream.operationNames, deadline: UInt64 = 2_000_000,
                   fence: @escaping () -> Void = {}) throws {
        let clock = self.clock
        stream = try InstalledBrowserSurfaceStream(transport: transport,
            identity: "surface:" + String(repeating: "a", count: 64), catalog: catalog,
            grant: EffectiveSurfaceGrant(coglet: owner, operations: names, resources: [], expires: 2_000_000),
            store: store, mailbox: mailbox, deadline: deadline, clock: { clock.now() }, fence: fence)
    }
    func send(_ type: String, _ body: CBORValue) throws {
        let payload = try SurfaceWire.encode(installedRecord([("type", .text(type)), ("body", body)]),
            from: .runtime, contractProfile: .surface02)
        let bytes = try SurfaceWire.frame(payload)
        let count = bytes.withUnsafeBytes { sendBytes($0) }
        guard count == bytes.count else { throw SurfaceFailure.system(errno) }
    }
    private func sendBytes(_ bytes: UnsafeRawBufferPointer) -> Int {
#if canImport(Darwin)
        Darwin.send(peer, bytes.baseAddress, bytes.count, 0)
#else
        Glibc.send(peer, bytes.baseAddress, bytes.count, Int32(MSG_NOSIGNAL))
#endif
    }
    func read() throws -> [CBORValue] {
        var frames: [[UInt8]] = []
        for _ in 0..<128 {
            var bytes = [UInt8](repeating: 0, count: 4096)
            let count = bytes.withUnsafeMutableBytes { recv(peer, $0.baseAddress, $0.count, 0) }
            if count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) { break }
            guard count > 0 else { throw SurfaceFailure.closed }
            try decoder.consume(bytes.prefix(count)) { frames.append($0) }
        }
        for frame in frames {
            let value = try SurfaceWire.decode(frame, from: .surface, contractProfile: .surface02)
            if value["type"] == .text("grants") { grantedBytes = frame }
        }
        return try frames.map { try SurfaceWire.decode($0, from: .surface, contractProfile: .surface02) }
    }
    @discardableResult func negotiate(version: String = "0.2") throws -> [CBORValue] {
        try stream!.pump()
        let hello = try XCTUnwrap(read().first)
        XCTAssertEqual(hello["type"], .text("hello"))
        XCTAssertFalse(stream!.isReady)
        XCTAssertEqual(originalFences.value, 0, "SDK initialization must not reap the bound original child")
        try send("hello_reply", installedRecord([
            ("selection", installedRecord([("version", .text(version))])),
            ("correlation_id", try XCTUnwrap(hello["body"]?["correlation_id"]))]))
        try stream!.pump()
        let output = try read()
        let grants = try XCTUnwrap(output.first { $0["type"] == .text("grants") })
        guard case .unsigned(let value)? = grants["body"]?["epoch"] else { throw SurfaceFailure.invalidFrame }
        epoch = value
        return output
    }
    func act(_ operation: String, id: String = String(repeating: "1", count: 32), args: CBORValue,
             grantEpoch: UInt64? = nil) throws {
        try send("act", installedRecord([("grant_epoch", .unsigned(grantEpoch ?? epoch)), ("action", installedRecord([
            ("id", .text(id)), ("coglet", .text(owner)), ("capability", .text(operation)), ("args", args),
            ("deadline", .unsigned(1_500_000)), ("correlation_id", .text(id))]))]))
        try stream!.pump()
    }
    func assertEOF(file: StaticString = #filePath, line: UInt = #line) {
        var byte: UInt8 = 0
        XCTAssertEqual(recv(peer, &byte, 1, 0), 0, "no further queued application bytes", file: file, line: line)
    }
}
final class InstalledBrowserSurfaceStreamTests: XCTestCase {
    func testProductRetireFencesOriginalOwnerBeforeActivation() throws {
        let f = try InstalledStreamFixture(); f.mailbox.retire()
        XCTAssertEqual(f.originalFences.value, 1)
    }
    func testInnerFailureFencesOriginalOwnerBeforeMailboxAndSDKTeardown() throws {
        for reason in ["expiry", "eof", "close"] {
            let f = try InstalledStreamFixture()
            let mailbox = f.mailbox
            let fenced = InstalledWakeCount()
            try f.construct(fence: { fenced.wake() })
            try f.negotiate()
            mailbox.setHandlers(.init(wake: {}, fence: { _ in
                XCTAssertGreaterThan(fenced.value, 0, "original owner fence must precede native mailbox teardown")
            }))
            switch reason {
            case "expiry": f.clock.set(2_000_000)
            case "eof": _ = shutdown(f.peer, SHUT_RDWR)
            default: f.stream?.close()
            }
            if reason != "close" { XCTAssertThrowsError(try f.stream?.pump()) }
            XCTAssertGreaterThan(fenced.value, 0)
            XCTAssertEqual(f.originalFences.value, 1)
            XCTAssertThrowsError(try mailbox.admit(owner: f.owner, operation: "browser.open"))
        }
    }
    func testStopOpenTurnDuringAdmissionSaveCannotDispatchAsSuccessor() throws {
        let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
        let original = f.mailbox.taskLifetime, wakes = InstalledWakeCount()
        var interrupted = false
        f.store.beforeSave = {
            guard !interrupted else { return }; interrupted = true
            f.mailbox.observe(operation: "browser.stopped", payload: [0xa0]); f.mailbox.openTurn()
            f.mailbox.setHandlers(.init(wake: { wakes.wake() }, fence: { _ in }))
        }
        XCTAssertThrowsError(try f.act("browser.keep", args: installedRecord([
            ("tab_id", .unsigned(1)), ("why", .text("result"))])))
        f.store.beforeSave = nil
        XCTAssertEqual(wakes.value, 0); f.mailbox.setHandlers(nil)
        XCTAssertTrue(interrupted); XCTAssertFalse(f.mailbox.taskLifetime === original)
        XCTAssertNil(f.mailbox.nextRunnable()); XCTAssertTrue(f.stream!.isClosed); f.assertEOF()
        let records = try CBORCodec.decodeProfile(f.store.bytes)["records"]
        XCTAssertNotNil(records?[f.owner + "/" + String(repeating: "1", count: 32)])
    }
    func testPrivateOpenReceiptCannotReplayOnOriginalOrResetSuccessorStream() throws {
        for successor in [false, true] {
            let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
            let args = installedRecord([("url", .text("https://example.com/")), ("task_label", .text("Face browser"))])
            try f.act("browser.open", args: args); _ = try f.read()
            let command = try XCTUnwrap(f.mailbox.nextRunnable()?.command)
            let snapshot = installedRecord([("tab_id", .unsigned(7)), ("nav_seq", .unsigned(1)),
                ("url", .text("https://example.com/")), ("title", .text("old private snapshot")),
                ("nodes", .array([])), ("truncated", .boolean(false))])
            f.mailbox.finish(command, .succeeded(try CBORCodec.encodeProfile(snapshot)))
            try f.stream!.pump(); _ = try f.read()
            var target = f
            if successor {
                f.stream!.close()
                let reset = try SurfaceSession(identity: "surface:" + String(repeating: "a", count: 64),
                    boundCoglets: [f.owner], operations: f.catalog.operations.filter {
                        InstalledBrowserSurfaceStream.operationNames.contains($0.name)
                    }, store: f.store, backend: BrowserSurfaceBackend(mailbox: BrowserSurfaceMailbox(clock: { 1_000 })),
                    contractProfile: .surface02, trustedCatalog: f.catalog, clock: { 1_000 })
                reset.disconnect(); try reset.localOperatorResetForNextConnection()
                target = try InstalledStreamFixture(store: f.store)
                try target.construct(); try target.negotiate()
                XCTAssertGreaterThan(target.epoch, f.epoch)
            }
            XCTAssertThrowsError(try target.act("browser.open", args: args, grantEpoch: f.epoch))
            XCTAssertTrue(target.stream!.isClosed); target.assertEOF()
            XCTAssertNil(target.mailbox.nextRunnable())
            let ledger = try CBORCodec.decodeProfile(f.store.bytes)
            XCTAssertNotNil(ledger["records"]?[f.owner + "/" + command.id]?["outcome"], "retain local evidence")
        }
    }
    func testNativeCommandLifetimeIsBoundedWithoutAnotherStreamPump() throws {
        for takeBeforeExpiry in [false, true] {
            let f = try InstalledStreamFixture(); try f.construct(deadline: 1_000_000)
            let negotiation = try f.negotiate()
            let grants = try XCTUnwrap(negotiation.first { $0["type"] == .text("grants") })
            guard case .array(let entries)? = grants["body"]?["entries"] else { return XCTFail("grants") }
            XCTAssertEqual(entries.first?["expires"], .unsigned(1_000_000))
            try f.act("browser.keep", args: installedRecord([("tab_id", .unsigned(1)), ("why", .text("result"))]))
            _ = try f.read()
            let command = takeBeforeExpiry ? try XCTUnwrap(f.mailbox.nextRunnable()?.command) : nil
            if let command { XCTAssertTrue(command.isCurrent) }
            f.clock.set(1_000_000)
            if let command { XCTAssertFalse(command.isCurrent) }
            XCTAssertNil(f.mailbox.nextRunnable())
            XCTAssertThrowsError(try f.stream!.pump())
            XCTAssertTrue(f.stream!.isClosed); f.assertEOF()
        }
    }
    func testStoppedClosesOriginalStreamBeforeAnyFurtherOutput() throws {
        let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
        let stopped = installedRecord([("reason", .text("user_toolbar_stop"))])
        f.mailbox.observe(operation: "browser.stopped", payload: try CBORCodec.encodeProfile(stopped))
        XCTAssertTrue(f.mailbox.isControlClosed)
        XCTAssertThrowsError(try f.stream!.pump())
        XCTAssertTrue(f.stream!.isClosed); XCTAssertNil(f.mailbox.nextRunnable()); f.assertEOF()
    }
    func testPrivateOpenSnapshotUsesOriginalReceiptStreamOnly() throws {
        for stop in 0...4 {
        let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
        try f.act("browser.open", args: installedRecord([
            ("url", .text("https://example.com/")), ("task_label", .text("Face browser"))]))
        _ = try f.read()
        let command = try XCTUnwrap(f.mailbox.nextRunnable()?.command)
        XCTAssertEqual(command.taskLabel, "Face browser")
        let snapshot = installedRecord([("tab_id", .unsigned(7)), ("nav_seq", .unsigned(1)),
            ("url", .text("https://example.com/")), ("title", .text("private fixture title")),
            ("nodes", .array([])), ("truncated", .boolean(false))])
        f.mailbox.finish(command, .succeeded(try CBORCodec.encodeProfile(snapshot)))
        if stop != 0 {
            if stop <= 2 { f.mailbox.observe(operation: "browser.stopped", payload: try CBORCodec.encodeProfile(installedRecord([("reason", .text("user_toolbar_stop"))]))) }
            if stop == 2 { f.mailbox.openTurn() }
            if stop == 3 { f.mailbox.endTasks() }; if stop == 4 { _ = f.mailbox.terminal(f.mailbox.taskLifetime) }
            XCTAssertThrowsError(try f.stream!.pump()); f.assertEOF()
            XCTAssertNotNil(try CBORCodec.decodeProfile(f.store.bytes)["records"]?[f.owner + "/" + command.id]?["outcome"])
            continue
        }
        try f.stream!.pump()
        let outcome = try XCTUnwrap(f.read().last?["body"]?["payload"])
        XCTAssertEqual(outcome["status"], .text("succeeded"))
        XCTAssertEqual(outcome["result"]?["title"], .text("private fixture title"))
        XCTAssertEqual(outcome["id"], .text(command.id))
        XCTAssertTrue(f.stream!.isReady)
        }
    }
    func testFenceDuringReceiptPersistenceKeepsOutcomeLocalAndSendsNothing() throws {
        let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
        try f.act("browser.keep", args: installedRecord([("tab_id", .unsigned(1)), ("why", .text("result"))]))
        _ = try f.read()
        let command = try XCTUnwrap(f.mailbox.nextRunnable()?.command)
        f.mailbox.finish(command, .succeeded([0xa0]))
        f.store.beforeSave = { f.mailbox.stop() }
        XCTAssertThrowsError(try f.stream!.pump())
        f.store.beforeSave = nil
        XCTAssertTrue(f.stream!.isClosed)
        let ledger = try CBORCodec.decodeProfile(f.store.bytes)
        XCTAssertNotNil(ledger["records"]?[f.owner + "/" + command.id]?["outcome"], "local receipt survives the output fence")
        f.assertEOF()
    }
    func testExpiryAtEveryWakeClockBoundaryNeverInstallsSurvivorEpoch() throws {
        for boundary in 1...24 {
            let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
            let epoch = f.epoch
            f.clock.expireAfterReads(boundary)
            for _ in 0..<8 {
                do { try f.stream!.pump() } catch { break }
            }
            XCTAssertTrue(f.stream!.isClosed, "boundary \(boundary)")
            let ledger = try CBORCodec.decodeProfile(f.store.bytes)
            XCTAssertEqual(ledger["epoch"], .unsigned(epoch + 1), "only terminal disconnect advances epoch, boundary \(boundary)")
            f.assertEOF()
        }
    }
    func testFiniteFrameBudgetCannotBeExtendedByHealthTraffic() throws {
        let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
        let health = installedRecord([("state", .text("ready")), ("pending", .unsigned(0)),
            ("clock", .unsigned(1_000)), ("correlation_id", .text(String(repeating: "3", count: 32)))])
        for _ in 1..<InstalledBrowserSurfaceStream.maximumFrames {
            try f.send("health", health); try f.stream!.pump()
        }
        try f.send("health", health)
        XCTAssertThrowsError(try f.stream!.pump())
        XCTAssertTrue(f.stream!.isClosed); f.assertEOF()
    }
    func testExactCapsGrantsAndRealMailboxReceiptStayOnOriginalSocket() throws {
        let f = try InstalledStreamFixture(); try f.construct()
        let output = try f.negotiate()
        XCTAssertTrue(f.stream!.isReady)
        let caps = try XCTUnwrap(output.first { $0["type"] == .text("capabilities") })
        guard case .array(let entries)? = caps["body"]?["entries"] else { return XCTFail("missing caps") }
        var names = Set<String>()
        for entry in entries {
            for key in ["events", "reads", "actions"] {
                guard case .array(let fields)? = entry[key] else { return XCTFail("missing operation list") }
                for field in fields { if case .text(let name) = field { names.insert(name) } }
            }
        }
        XCTAssertEqual(names, InstalledBrowserSurfaceStream.operationNames)
        let grants = try XCTUnwrap(output.first { $0["type"] == .text("grants") })
        guard case .array(let granted)? = grants["body"]?["entries"] else { return XCTFail("missing grants") }
        XCTAssertEqual(granted.count, 1); XCTAssertEqual(granted.first?["coglet"], .text(f.owner))
        let args = installedRecord([("tab_id", .unsigned(1)), ("why", .text("result"))])
        try f.act("browser.keep", args: args)
        let admission = try f.read()
        XCTAssertFalse(admission.contains { $0["body"]?["kind"] == .text("action.outcome") }, "transport write/admission is NOT a receipt")
        let command = try XCTUnwrap(f.mailbox.nextRunnable()?.command)
        XCTAssertEqual(command.operation, "browser.keep")
        XCTAssertEqual(command.epoch, f.epoch)
        f.mailbox.finish(command, .succeeded(try CBORCodec.encodeProfile(.map([]))))
        try f.stream!.pump()
        let receipt = try XCTUnwrap(f.read().last)
        XCTAssertEqual(receipt["body"]?["payload"]?["status"], .text("succeeded"))
        XCTAssertEqual(receipt["body"]?["payload"]?["id"], .text(command.id))
        f.stream!.close(); f.assertEOF()
    }
    func testRefusesGrantWideningBeforeHelloAndPermanentlyFencesStartup() throws {
        let f = try InstalledStreamFixture()
        XCTAssertThrowsError(try f.construct(names: InstalledBrowserSurfaceStream.operationNames.union(["browser.commit"])))
        XCTAssertThrowsError(try f.mailbox.activate(incarnation: 1, epoch: 1,
            grant: BrowserSurfaceGrant(owner: f.owner, operations: ["browser.keep"], expires: 2_000_000)))
        f.assertEOF()
    }
    func testRefuses01FallbackAndDoesNotActivateMailbox() throws {
        let f = try InstalledStreamFixture(); try f.construct()
        XCTAssertThrowsError(try f.negotiate(version: "0.1"))
        XCTAssertTrue(f.stream!.isClosed)
        XCTAssertThrowsError(try f.mailbox.admit(owner: f.owner, operation: "browser.open"))
        f.assertEOF()
    }
    func testUnadvertisedOperationAndStaleEpochNeverReachMailbox() throws {
        let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
        try f.act("browser.close", args: installedRecord([("tab_id", .unsigned(1))]))
        XCTAssertNil(f.mailbox.nextRunnable()); _ = try f.read()
        try f.act("browser.keep", id: String(repeating: "2", count: 32),
            args: installedRecord([("tab_id", .unsigned(1)), ("why", .text("result"))]), grantEpoch: f.epoch + 1)
        XCTAssertNil(f.mailbox.nextRunnable())
        XCTAssertTrue(f.stream!.isReady)
    }
    func testFenceBeforeWakeDiscardsAlreadyQueuedTransportFrames() throws {
        let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
        try f.transport.enqueue(f.grantedBytes)
        f.mailbox.stop()
        XCTAssertThrowsError(try f.stream!.pump())
        XCTAssertTrue(f.stream!.isClosed)
        XCTAssertThrowsError(try f.transport.flush())
        f.assertEOF()
        XCTAssertThrowsError(try f.stream!.pump(), "no reconnect/rebind")
    }
    func testExpiryBeforeWakeClosesWithoutPublishingRenewedGrants() throws {
        let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
        f.clock.set(2_000_000)
        XCTAssertThrowsError(try f.stream!.pump())
        XCTAssertTrue(f.stream!.isClosed)
        XCTAssertThrowsError(try f.mailbox.admit(owner: f.owner, operation: "browser.keep"))
        f.assertEOF()
    }
    func testClockRollbackAndLedgerFailureAreTerminal() throws {
        do {
            let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
            f.clock.set(999)
            XCTAssertThrowsError(try f.stream!.pump()); f.assertEOF()
        }
        do {
            let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
            f.store.failSave = true
            XCTAssertThrowsError(try f.act("browser.keep", args: installedRecord([
                ("tab_id", .unsigned(1)), ("why", .text("result"))])))
            XCTAssertNil(f.mailbox.nextRunnable()); f.assertEOF()
        }
    }
    func testCloseFencesNativeCommandBeforeSessionDisconnectSave() throws {
        let f = try InstalledStreamFixture(); try f.construct(); try f.negotiate()
        try f.act("browser.keep", args: installedRecord([("tab_id", .unsigned(1)), ("why", .text("result"))]))
        _ = try f.read()
        let command = try XCTUnwrap(f.mailbox.nextRunnable()?.command)
        XCTAssertTrue(command.isCurrent)
        var saves = 0
        f.store.beforeSave = {
            saves += 1
            XCTAssertFalse(command.isCurrent, "native mailbox must be fenced BEFORE SDK disconnect persists")
        }
        f.stream!.close()
        XCTAssertGreaterThan(saves, 0)
        XCTAssertFalse(command.isCurrent)
        f.assertEOF()
    }
}

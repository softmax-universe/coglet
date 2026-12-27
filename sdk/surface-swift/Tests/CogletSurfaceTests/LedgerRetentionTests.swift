import XCTest
import CogletTypes
@testable import CogletSurface

private let identity = "surface:" + String(repeating: "a", count: 64)
private let owner = "coglet:" + String(repeating: "b", count: 64)
private let requestID = String(repeating: "1", count: 32)
private let day = SurfaceLedger.retentionMicroseconds
private let second: UInt64 = 1_000_000

private final class Store: SurfaceLedgerStore {
    var bytes: [UInt8] = [0xa0]
    func load() throws -> [UInt8] { bytes }
    func save(_ bytes: [UInt8]) throws { self.bytes = bytes }
}
private final class Clock { var now: UInt64 = 0 }
private final class Backend: SurfaceNativeBackend {
    var begins = 0
    var result: NativeSurfaceResult? = .succeeded(.map([]))
    func preflight(action: CBORValue, now: UInt64) throws {}
    func begin(action: CBORValue, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? { begins += 1; return result }
    func read(operation: String, args: CBORValue, owner: String, now: UInt64) throws -> CBORValue { .map([]) }
    func stop(owner: String?) {}
}

final class LedgerRetentionTests: XCTestCase {
    private func id(_ n: Int) -> String { String(format: "%032x", n) }
    private func key(_ n: Int) -> String { owner + "/" + id(n) }

    private func action(_ n: Int, epoch: UInt64, deadline: UInt64) throws -> [UInt8] {
        try SurfaceWire.encode(.message("act", .record([("grant_epoch", .unsigned(epoch)), ("action", .record([
            ("id", .text(id(n))), ("coglet", .text(owner)), ("capability", .text("expression.set_expression")),
            ("args", .record([("expression", .text("listening")), ("intensity", .unsigned(500)), ("duration_ms", .unsigned(1000))])),
            ("deadline", .unsigned(deadline)), ("correlation_id", .text(requestID))]))])), from: .runtime)
    }

    private func open(_ store: Store, _ backend: Backend, _ clock: Clock) throws -> SurfaceSession {
        let grant = EffectiveSurfaceGrant(coglet: owner, operations: ["expression.set_expression"],
            resources: ["display.face"], expires: 1_000 * day)
        let session = try SurfaceSession(identity: identity, boundCoglets: [owner],
            operations: SurfaceOperation.builtins.filter { $0.entry == "expression.control" },
            store: store, backend: backend, initialGrants: [grant], clock: { clock.now }, correlation: { requestID })
        try session.start()
        _ = session.drain()
        try session.receive(SurfaceWire.encode(.message("hello_reply", .record([
            ("selection", .record([("version", .text("0.1"))])), ("correlation_id", .text(requestID))])), from: .runtime))
        _ = session.drain()
        return session
    }

    private func send(_ session: SurfaceSession, _ bytes: [UInt8]) throws -> [CBORValue] {
        try session.receive(bytes)
        return try session.drain().map { try SurfaceWire.decode($0, from: .surface) }
    }

    private func records(_ store: Store) throws -> [String: SurfaceActionRecord] {
        try SurfaceLedger(store: store, identity: identity).records
    }

    /// 1024 succeeded actions as an earlier version wrote them: no retention keys.
    private func fullStore() throws -> Store {
        let store = Store()
        let ledger = try SurfaceLedger(store: store, identity: identity)
        for n in 0..<1024 {
            let accept = CBORValue.record([("id", .text(id(n))), ("correlation_id", .text(requestID)), ("accepted", .boolean(true))])
            let outcome = CBORValue.record([("id", .text(id(n))), ("correlation_id", .text(requestID)),
                ("status", .text("succeeded")), ("result", .map([]))])
            ledger.records[key(n)] = .init(envelope: try action(n, epoch: 1, deadline: second), accept: accept, outcome: outcome)
        }
        ledger.running = false
        try ledger.save()
        XCTAssertNil(try CBORCodec.decodeProfile(store.bytes)["records"]?[key(0)]?["retain_since"])
        return store
    }

    func testFullLedgerKeepsReceiptsAndRefusesInsideWindow() throws {
        let store = try fullStore(), backend = Backend(), clock = Clock()
        let session = try open(store, backend, clock)
        clock.now = day + second - 1
        let retry = try send(session, action(0, epoch: 1, deadline: second))
        XCTAssertEqual(retry.first?["body"]?["accepted"], .boolean(true))
        XCTAssertEqual(retry.last?["body"]?["payload"]?["status"], .text("succeeded"))
        XCTAssertThrowsError(try session.receive(action(2000, epoch: 1, deadline: clock.now + second)))
        XCTAssertEqual(try records(store).count, 1024)
        XCTAssertEqual(backend.begins, 0)
    }

    func testFullLedgerAcceptsNewActionAfterWindow() throws {
        let store = try fullStore(), backend = Backend(), clock = Clock()
        let session = try open(store, backend, clock)
        clock.now = day + second
        let response = try send(session, action(2000, epoch: 1, deadline: clock.now + second))
        XCTAssertEqual(response.first?["body"]?["accepted"], .boolean(true))
        XCTAssertEqual(backend.begins, 1)
        XCTAssertEqual(try records(store).keys.sorted(), [key(2000)])
    }

    func testClockRestartDropsNothingEarly() throws {
        let store = Store(), backend = Backend(), clock = Clock()
        clock.now = 10 * day
        let first = try open(store, backend, clock)
        _ = try send(first, action(1, epoch: first.grantEpoch, deadline: clock.now + second)) // succeeds
        _ = try send(first, action(2, epoch: first.grantEpoch + 1, deadline: clock.now + second)) // rejected
        backend.result = nil
        _ = try send(first, action(3, epoch: first.grantEpoch, deadline: clock.now + second)) // pending
        first.disconnect() // cancels it, before any window has started

        clock.now = 0
        _ = try open(store, backend, clock)
        XCTAssertEqual(try records(store).count, 3)
        XCTAssertEqual(try records(store).values.compactMap { $0.age?.since }, [0, 0, 0])
        clock.now = day - 1
        _ = try open(store, backend, clock)
        XCTAssertEqual(try records(store).count, 3)
        // The window plus the longest admitted deadline lead has passed.
        clock.now = day + 60 * second
        _ = try open(store, backend, clock)
        XCTAssertEqual(try records(store).count, 0)
    }

    func testPendingIsKeptAndRejectionWaitsForItsDeadline() throws {
        let store = Store(), backend = Backend(), clock = Clock()
        backend.result = nil
        let session = try open(store, backend, clock)
        _ = try send(session, action(1, epoch: 1, deadline: second))
        // Rejected: the deadline is too far ahead. It counts from that deadline.
        _ = try send(session, action(2, epoch: 1, deadline: day))
        _ = try send(session, action(3, epoch: 1, deadline: second)) // starts the window of 2
        clock.now = 2 * day - 1
        _ = try send(session, action(4, epoch: 1, deadline: clock.now + second))
        XCTAssertEqual(try records(store).keys.sorted(), [key(1), key(2), key(3), key(4)])
        clock.now = 2 * day
        _ = try send(session, action(5, epoch: 1, deadline: clock.now + second))
        XCTAssertEqual(try records(store).keys.sorted(), [key(1), key(3), key(4), key(5)])
    }
}

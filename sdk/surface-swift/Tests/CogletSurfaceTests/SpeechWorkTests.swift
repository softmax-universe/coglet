import XCTest
import CogletTypes
@testable import CogletSurface

private final class WorkStore: SurfaceLedgerStore {
    var bytes: [UInt8] = [0xa0]
    func load() throws -> [UInt8] { bytes }
    func save(_ bytes: [UInt8]) throws { self.bytes = bytes }
}
private final class WorkBackend: SurfaceNativeBackend {
    var begins = 0
    func preflight(action: CBORValue, now: UInt64) throws {}
    func begin(action: CBORValue, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? { begins += 1; return nil }
    func read(operation: String, args: CBORValue, owner: String, now: UInt64) throws -> CBORValue { .map([]) }
    func stop(owner: String?) {}
}
final class SpeechWorkTests: XCTestCase {
    let owner = "coglet:" + String(repeating: "b", count: 64)
    let id = String(repeating: "1", count: 32)
    private func setup(_ store: WorkStore, _ backend: WorkBackend) throws -> SurfaceSession {
        let operations = SurfaceOperation.builtins.filter { $0.entry == "speech.work" || $0.entry == "speech.control" }
        let session = try SurfaceSession(identity: "surface:" + String(repeating: "a", count: 64), boundCoglets: [owner],
            operations: operations, store: store, backend: backend,
            initialGrants: [.init(coglet: owner, operations: Set(operations.map(\.name)), resources: ["audio.mic", "audio.speaker"], expires: 100_000_000)],
            clock: { 0 }, correlation: { String(repeating: "1", count: 32) })
        try session.start(); _ = session.drain()
        try session.receive(SurfaceWire.encode(.message("hello_reply", .record([
            ("selection", .record([("version", .text("0.1"))])), ("correlation_id", .text(id))])), from: .runtime))
        _ = session.drain()
        return session
    }
    func request(_ n: Int = 1, epoch: UInt64, text: String = "question") -> CBORValue {
        .record([("turn", .text(id)), ("call", .text(String(format: "%032x", n))), ("epoch", .unsigned(epoch)),
            ("name", .text("face.ask")), ("arguments", .record([("question", .text(text))]))])
    }
    func testBatchReservesBeforeDispatchAndRejectsFifthWithoutPartialPublication() throws {
        let s = try setup(WorkStore(), WorkBackend()), epoch = s.workEpoch
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        XCTAssertThrowsError(try s.stageSpeechWork(token, expectedEpoch: epoch, requests: (1...5).map { request($0, epoch: epoch) }))
        XCTAssertTrue(s.drain().isEmpty)
        XCTAssertTrue(try s.stageSpeechWork(token, expectedEpoch: epoch, requests: (1...4).map { request($0, epoch: epoch) }))
        XCTAssertEqual(s.drain().count, 4)
        XCTAssertTrue(try s.stageSpeechWork(token, expectedEpoch: epoch, requests: [request(epoch: epoch)]))
        XCTAssertTrue(s.drain().isEmpty)
        XCTAssertThrowsError(try s.stageSpeechWork(token, expectedEpoch: epoch, requests: [request(epoch: epoch, text: "changed")]))
        try s.close()
    }
    func testAdmittedCompletionEmitsWorkDoneBeforeOutcomeAndRetryDoesNotRepeatWorkDone() throws {
        let b = WorkBackend(), s = try setup(WorkStore(), b), epoch = s.workEpoch
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        XCTAssertTrue(try s.stageSpeechWork(token, expectedEpoch: epoch, requests: [request(epoch: epoch)])); _ = s.drain()
        let args = CBORValue.record([("turn", .text(id)), ("call", .text(String(format: "%032x", 1))), ("epoch", .unsigned(epoch)),
            ("status", .text("succeeded")), ("value", .record([("summary", .text("verified"))]))])
        let action = CBORValue.record([("id", .text(id)), ("coglet", .text(owner)), ("capability", .text("speech.work_result")),
            ("args", args), ("deadline", .unsigned(1_000_000)), ("correlation_id", .text(id))])
        let bytes = try SurfaceWire.encode(.message("act", .record([("grant_epoch", .unsigned(s.grantEpoch)), ("action", action)])), from: .runtime)
        try s.receive(bytes); _ = s.drain(); XCTAssertEqual(b.begins, 1)
        try s.complete(owner: owner, id: id, epoch: s.grantEpoch, result: .succeeded(.map([])))
        let done = try s.drain().map { try SurfaceWire.decode($0, from: .surface) }
        XCTAssertEqual(done.map { $0["body"]?["kind"] }, [.text("speech.work_done"), .text("action.outcome")])
        try s.receive(bytes)
        let retry = try s.drain().map { try SurfaceWire.decode($0, from: .surface) }
        XCTAssertFalse(retry.contains { $0["body"]?["kind"] == .text("speech.work_done") })
        XCTAssertEqual(b.begins, 1); try s.close()
    }
    func testFencingCancelsInOrderRejectsLateCallbacksAndPersistsEpochAcrossRestart() throws {
        let store = WorkStore(), s = try setup(store, WorkBackend()), epoch = s.workEpoch
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        XCTAssertTrue(try s.stageSpeechWork(token, expectedEpoch: epoch, requests: [request(epoch: epoch), request(2, epoch: epoch)])); _ = s.drain()
        try s.fenceSpeechWork(token)
        let cancelled = try s.drain().map { try SurfaceWire.decode($0, from: .surface) }
        XCTAssertEqual(cancelled.count, 2)
        XCTAssertEqual(cancelled[0]["body"]?["payload"]?["status"], .text("cancelled"))
        XCTAssertFalse(try s.stageSpeechWork(token, expectedEpoch: epoch, requests: [request(3, epoch: epoch)]))
        let fenced = s.workEpoch; try s.close()
        let restarted = try setup(store, WorkBackend())
        XCTAssertGreaterThan(restarted.workEpoch, fenced); try restarted.close()
    }
}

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
    private func associate(_ s: SurfaceSession, _ token: NativeObservationToken, _ n: Int = 1, epoch: UInt64) throws -> Bool {
        try s.associateNativeSpeechWork(token, expectedEpoch: epoch, turn: id,
                                       call: String(format: "%032x", n), name: "browser.read")
    }
    private func settle(_ s: SurfaceSession, _ token: NativeObservationToken, _ n: Int = 1, epoch: UInt64) throws -> Bool {
        try s.settleNativeSpeechWork(token, expectedEpoch: epoch, turn: id, call: String(format: "%032x", n))
    }
    func testNativeAssociationAndSettlementEmitNothingAndNeverBeginProvider() throws {
        let backend = WorkBackend(), s = try setup(WorkStore(), backend), epoch = s.workEpoch
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        XCTAssertTrue(try associate(s, token, epoch: epoch))
        XCTAssertTrue(s.drain().isEmpty) // In particular, no duplicate speech.work_intent.
        XCTAssertTrue(try settle(s, token, epoch: epoch))
        XCTAssertTrue(s.drain().isEmpty) // Native writer owns terminal publication too.
        XCTAssertFalse(try settle(s, token, epoch: epoch))
        XCTAssertFalse(try settle(s, token, 2, epoch: epoch))
        XCTAssertThrowsError(try associate(s, token, epoch: epoch)) // Retained tombstone.
        XCTAssertEqual(backend.begins, 0)
        try s.close()
    }
    func testNativeAssociationSharesFourPendingBoundAndSettlementReleasesSlot() throws {
        let s = try setup(WorkStore(), WorkBackend()), epoch = s.workEpoch
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        // Both paths count against the same owner budget.
        XCTAssertTrue(try s.stageSpeechWork(token, expectedEpoch: epoch, requests: [request(epoch: epoch)]))
        _ = s.drain()
        for n in 2...4 { XCTAssertTrue(try associate(s, token, n, epoch: epoch)) }
        XCTAssertThrowsError(try associate(s, token, 5, epoch: epoch)) { error in
            XCTAssertEqual((error as? NativeSurfaceError)?.code, "resource_exhausted")
        }
        XCTAssertTrue(try settle(s, token, 2, epoch: epoch))
        XCTAssertTrue(try associate(s, token, 5, epoch: epoch))
        XCTAssertTrue(s.drain().isEmpty)
        try s.close()
    }
    func testNativeAssociationRetains128TotalBoundIncludingTerminalCalls() throws {
        let s = try setup(WorkStore(), WorkBackend()), epoch = s.workEpoch
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        for n in 1...128 {
            XCTAssertTrue(try associate(s, token, n, epoch: epoch))
            XCTAssertTrue(try settle(s, token, n, epoch: epoch))
        }
        XCTAssertThrowsError(try associate(s, token, 129, epoch: epoch)) { error in
            XCTAssertEqual((error as? NativeSurfaceError)?.code, "resource_exhausted")
        }
        XCTAssertThrowsError(try associate(s, token, 1, epoch: epoch))
        XCTAssertTrue(s.drain().isEmpty)
        try s.close()
    }
    func testNativeAssociationRefusesDuplicatesCrossModeAndInvalidMetadata() throws {
        let s = try setup(WorkStore(), WorkBackend()), epoch = s.workEpoch
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        XCTAssertThrowsError(try s.associateNativeSpeechWork(token, expectedEpoch: epoch,
            turn: "invalid", call: id, name: "browser.read"))
        XCTAssertThrowsError(try s.associateNativeSpeechWork(token, expectedEpoch: epoch,
            turn: id, call: id, name: "invalid name"))
        XCTAssertTrue(try associate(s, token, epoch: epoch))
        XCTAssertThrowsError(try associate(s, token, epoch: epoch))
        XCTAssertThrowsError(try s.associateNativeSpeechWork(token, expectedEpoch: epoch,
            turn: id, call: String(format: "%032x", 1), name: "browser.other"))
        XCTAssertThrowsError(try s.settleNativeSpeechWork(token, expectedEpoch: epoch,
            turn: String(repeating: "2", count: 32), call: String(format: "%032x", 1)))
        XCTAssertThrowsError(try s.stageSpeechWork(token, expectedEpoch: epoch, requests: [request(epoch: epoch)]))
        XCTAssertTrue(try s.stageSpeechWork(token, expectedEpoch: epoch, requests: [request(2, epoch: epoch)]))
        _ = s.drain()
        XCTAssertThrowsError(try associate(s, token, 2, epoch: epoch))
        XCTAssertThrowsError(try settle(s, token, 2, epoch: epoch))
        XCTAssertTrue(try settle(s, token, epoch: epoch)) // Conflicts did not finish it.
        XCTAssertTrue(s.drain().isEmpty)
        try s.close()
    }
    func testNativeFencesRejectLateCallbacksWithoutPublishingNativeCancellation() throws {
        let s = try setup(WorkStore(), WorkBackend()), epoch = s.workEpoch
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        XCTAssertTrue(try associate(s, token, epoch: epoch))
        try s.fenceSpeechWork(token)
        XCTAssertTrue(s.drain().isEmpty)
        XCTAssertFalse(try settle(s, token, epoch: epoch))
        XCTAssertFalse(try associate(s, token, epoch: epoch))
        let current = s.workEpoch
        XCTAssertTrue(try associate(s, token, epoch: current))
        let replacement = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        XCTAssertFalse(try settle(s, token, epoch: current))
        XCTAssertFalse(try associate(s, token, epoch: s.workEpoch))
        XCTAssertFalse(try settle(s, replacement, epoch: current))
        XCTAssertTrue(try associate(s, replacement, epoch: s.workEpoch))
        let lastEpoch = s.workEpoch
        s.closeNativeObservationSession(replacement)
        XCTAssertFalse(try settle(s, replacement, epoch: lastEpoch))
        XCTAssertTrue(s.drain().isEmpty)
        try s.close()
    }
    func testNativeCallRejectsOrdinaryWorkResultBeforeProviderDispatch() throws {
        let b = WorkBackend(), s = try setup(WorkStore(), b), epoch = s.workEpoch
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        XCTAssertTrue(try associate(s, token, epoch: epoch))
        let args = CBORValue.record([("turn", .text(id)), ("call", .text(String(format: "%032x", 1))),
            ("epoch", .unsigned(epoch)), ("status", .text("succeeded")), ("value", .map([]))])
        let action = CBORValue.record([("id", .text(id)), ("coglet", .text(owner)), ("capability", .text("speech.work_result")),
            ("args", args), ("deadline", .unsigned(1_000_000)), ("correlation_id", .text(id))])
        try s.receive(SurfaceWire.encode(.message("act", .record([
            ("grant_epoch", .unsigned(s.grantEpoch)), ("action", action)])), from: .runtime))
        let frames = try s.drain().map { try SurfaceWire.decode($0, from: .surface) }
        XCTAssertEqual(frames.count, 1)
        XCTAssertEqual(frames.first?["body"]?["accepted"], .boolean(false))
        XCTAssertEqual(frames.first?["body"]?["error"]?["code"], .text("permission_denied"))
        XCTAssertEqual(b.begins, 0)
        XCTAssertTrue(try settle(s, token, epoch: epoch))
        XCTAssertTrue(s.drain().isEmpty)
        try s.close()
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

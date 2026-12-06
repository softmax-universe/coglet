import XCTest
import CogletTypes
@testable import CogletSurface
#if os(macOS)
import Darwin
#endif
private final class IngressStore: SurfaceLedgerStore {
    var bytes: [UInt8] = [0xa0]
    var onSave: (() throws -> Void)?
    var beforeSave: (() throws -> Void)?
    func load() throws -> [UInt8] { bytes }
    func save(_ bytes: [UInt8]) throws { try beforeSave?(); self.bytes = bytes; try onSave?() }
    var sequence: UInt64 { get throws { try CBORCodec.decodeProfile(bytes)["sequence"]!.uintValue! } }
}
private final class IngressBackend: SurfaceNativeBackend {
    var begins = 0
    var onStop: (() -> Void)?
    func preflight(action: CBORValue, now: UInt64) throws {}
    func begin(action: CBORValue, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? { begins += 1; return nil }
    func read(operation: String, args: CBORValue, owner: String, now: UInt64) throws -> CBORValue { .map([]) }
    func stop(owner: String?) { onStop?() }
}
/// Trusted-host SDK fixtures; not runtime admission, TLS or installation proof.
final class NativeSpeechIngressTests: XCTestCase {
    private let owner = "coglet:" + String(repeating: "b", count: 64)
    private let source = "surface:" + String(repeating: "a", count: 64)
    private let id = String(repeating: "1", count: 32)
    private func setup(_ store: any SurfaceLedgerStore, clock: @escaping () -> UInt64 = { 0 },
                       correlation: (() -> String)? = nil, backend: IngressBackend = IngressBackend(), other: String? = nil) throws -> SurfaceSession {
        let operations = SurfaceOperation.builtins.filter { $0.entry == "speech.work" || $0.entry == "speech.control" }
        let s = try SurfaceSession(identity: source, boundCoglets: Set([owner] + [other].compactMap { $0 }), operations: operations,
            store: store, backend: backend, initialGrants: [
                .init(coglet: owner, operations: Set(operations.map(\.name)), resources: ["audio.mic", "audio.speaker"], expires: 100_000_000)
            ] + (other.map { [.init(coglet: $0, operations: ["speech.config"], resources: [], expires: 100_000_000)] } ?? []),
            clock: clock, correlation: { correlation?() ?? String(repeating: "1", count: 32) })
        try s.start(); _ = s.drain()
        try s.receive(SurfaceWire.encode(.message("hello_reply", .record([
            ("selection", .record([("version", .text("0.1"))])), ("correlation_id", .text(id))])), from: .runtime))
        _ = s.drain()
        return s
    }
    private func ack(_ s: SurfaceSession, _ r: NativeSpeechIngressReservation,
                     source: String? = nil, sequence: UInt64? = nil, time: UInt64? = nil,
                     correlation: String? = nil, call: String? = nil, owner: String? = nil,
                     epoch: UInt64? = nil, turn: String? = nil, name: String = "face.do", grantEpoch: UInt64? = nil) throws -> Bool {
        try s.acknowledgeNativeSpeechIngress(r, owner: owner ?? r.owner, workEpoch: epoch ?? r.workEpoch,
            grantEpoch: grantEpoch ?? r.grantEpoch,
            source: source ?? r.source, sequence: sequence ?? r.sequence,
            logicalTime: time ?? r.logicalTime, correlationID: correlation ?? r.correlationID,
            turn: turn ?? id, call: call ?? id, name: name)
    }
    private func start(_ s: SurfaceSession, _ token: NativeObservationToken) throws {
        XCTAssertTrue(try s.publishObservation(token, kind: "speech.start", payload: .record([
            ("utterance", .text(id)), ("position_ms", .unsigned(0))])))
    }
    func testReservationUsesSameDurableAllocatorAndAckEmitsNoDuplicateIngress() throws {
        let store = IngressStore(), s = try setup(store)
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        try start(s, token)
        let before = try SurfaceWire.decode(s.drain().first!, from: .surface)["body"]!["seq"]!.uintValue!
        let r = try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id)
        XCTAssertEqual(r.sequence, before + 1); XCTAssertEqual(try store.sequence, r.sequence + 1)
        XCTAssertEqual(r.source, source); XCTAssertEqual(r.logicalTime, 0); XCTAssertEqual(r.correlationID, id)
        XCTAssertTrue(s.drain().isEmpty)
        XCTAssertTrue(try ack(s, r)); XCTAssertTrue(s.drain().isEmpty)
        XCTAssertTrue(try s.settleNativeSpeechWork(token, expectedEpoch: s.workEpoch, turn: id, call: id))

        XCTAssertTrue(try s.publishObservation(token, kind: "speech.start", payload: .record([
            ("utterance", .text(String(repeating: "2", count: 32))), ("position_ms", .unsigned(0))])))
        let after = try s.drain().map { try SurfaceWire.decode($0, from: .surface) }
        XCTAssertEqual(after.count, 1)
        XCTAssertEqual(try XCTUnwrap(after.first)["body"]?["seq"], .unsigned(r.sequence + 1))
        try s.close()
    }
    func testReservationRechecksQueueAndCustodyAfterInjectedCallbacks() throws {
        for mode in 0...2 {
            let store = IngressStore()
            var onClock: (() -> Void)?, onCorrelation: (() -> Void)?
            let s = try setup(store, clock: { onClock?(); return 0 }, correlation: {
                onCorrelation?(); return self.id
            })
            let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            let before = try store.sequence
            var nested: NativeSpeechIngressReservation?
            let callback: () -> Void = {
                onClock = nil; onCorrelation = nil
                if mode == 2 {
                    nested = try? s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: self.id)
                } else { try? self.start(s, t) }
            }
            if mode == 0 { onClock = callback } else { onCorrelation = callback }
            XCTAssertThrowsError(try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: id))
            XCTAssertEqual(try store.sequence, before + 1, "only the callback consumed a position")
            XCTAssertTrue(s.drain().isEmpty, "uncertain ordering retires the stream")
            if mode == 2 { XCTAssertNotNil(nested); XCTAssertFalse(try ack(s, nested!)) }
            try s.close()
        }
    }
    func testAckHoldsBarrierUntilSharedPendingAndRetainedBudgetsAreCharged() throws {
        for retained in [3, 127] {
            var onClock: (() -> Void)?
            let s = try setup(IngressStore(), clock: { onClock?(); return 0 })
            let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch), epoch = s.workEpoch
            for n in 1...retained {
                let call = String(format: "%032x", n)
                XCTAssertTrue(try s.associateNativeSpeechWork(t, expectedEpoch: epoch, turn: id, call: call, name: "face.do"))
                if retained == 127 { XCTAssertTrue(try s.settleNativeSpeechWork(t, expectedEpoch: epoch, turn: id, call: call)) }
            }
            let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: epoch, turn: id)
            var callbackRan = false
            onClock = {
                onClock = nil; callbackRan = true
                do {
                    _ = try s.reserveNativeSpeechIngress(t, expectedEpoch: epoch, turn: self.id)
                    XCTFail("ack must retain the reservation barrier")
                } catch { XCTAssertEqual((error as? NativeSurfaceError)?.code, "conflict") }
                do {
                    _ = try s.associateNativeSpeechWork(t, expectedEpoch: epoch,
                        turn: self.id, call: String(format: "%032x", 129), name: "face.do")
                    XCTFail("ack must exclude direct association too")
                } catch { XCTAssertEqual((error as? NativeSurfaceError)?.code, "conflict") }
            }
            XCTAssertTrue(try ack(s, r, call: String(format: "%032x", 128)))
            XCTAssertTrue(callbackRan)
            XCTAssertThrowsError(try s.reserveNativeSpeechIngress(t, expectedEpoch: epoch, turn: id))
            XCTAssertTrue(s.drain().isEmpty)
            try s.close()
        }
    }
    func testSettlementRejectsObservationReplacementDuringClockCallback() throws {
        var onClock: (() -> Void)?
        let s = try setup(IngressStore(), clock: { onClock?(); return 0 })
        let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch), epoch = s.workEpoch
        XCTAssertTrue(try s.associateNativeSpeechWork(t, expectedEpoch: epoch, turn: id, call: id, name: "face.do"))
        onClock = {
            onClock = nil
            _ = try? s.openNativeObservationSession(owner: self.owner, epoch: s.grantEpoch)
        }
        XCTAssertFalse(try s.settleNativeSpeechWork(t, expectedEpoch: epoch, turn: id, call: id))
        XCTAssertTrue(s.drain().isEmpty)
        try s.close()
    }
    func testReservationTimeFollowsAnEarlierFramePublishedAndDrainedByCorrelationCallback() throws {
        var now: UInt64 = 0, onCorrelation: (() -> Void)?
        let s = try setup(IngressStore(), clock: { now }, correlation: {
            onCorrelation?(); return self.id
        })
        let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        var earlier: CBORValue?
        onCorrelation = {
            onCorrelation = nil; now = 10
            try? self.start(s, t)
            earlier = try? s.drain().first.map { try SurfaceWire.decode($0, from: .surface) }
        }
        let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: id)
        XCTAssertEqual(earlier?["body"]?["logical_time"], .unsigned(10))
        XCTAssertEqual(earlier?["body"]?["seq"], .unsigned(r.sequence - 1))
        XCTAssertEqual(r.logicalTime, 10)
        XCTAssertTrue(try ack(s, r))
        try s.close()
    }
    func testNativeIngressCannotCompleteInsideAnOrdinaryObservationCallback() throws {
        for staging in [false, true] {
            var now: UInt64 = 0, onCorrelation: (() -> Void)?
            let s = try setup(IngressStore(), clock: { now }, correlation: { onCorrelation?(); return self.id })
            let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            var rejected = false
            onCorrelation = {
                onCorrelation = nil; now = 10
                do {
                    let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: self.id)
                    _ = try self.ack(s, r)
                    XCTFail("native ingress must not enter an in-flight ordinary observation")
                } catch { rejected = true; XCTAssertEqual((error as? NativeSurfaceError)?.code, "conflict") }
            }
            if staging {
                XCTAssertTrue(try s.stageSpeechWork(t, expectedEpoch: s.workEpoch, requests: [.record([
                    ("turn", .text(id)), ("call", .text(String(repeating: "2", count: 32))),
                    ("epoch", .unsigned(s.workEpoch)), ("name", .text("face.ask")), ("arguments", .map([]))])]))
            } else { try start(s, t) }
            XCTAssertTrue(rejected)
            XCTAssertEqual(s.drain().count, 1)
            let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: id)
            XCTAssertEqual(r.logicalTime, 10)
            XCTAssertTrue(try ack(s, r))
            try s.close()
        }
    }
    func testStopCallbackCannotReserveOrAcknowledgeDuringLifecycleFencing() throws {
        for fence in 0...2 {
            let backend = IngressBackend(), s = try setup(IngressStore(), backend: backend)
            let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            let r = fence == 0 ? nil : try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: id)
            var called = false
            backend.onStop = {
                backend.onStop = nil; called = true
                do {
                    _ = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: self.id)
                    XCTFail("stop callback cannot reserve native ingress")
                } catch {}
                if let r { XCTAssertEqual(try? self.ack(s, r), false) }
            }
            if fence == 0 { s.disconnect() }
            else if fence == 1 { s.closeNativeObservationSession(t) }
            else { XCTAssertThrowsError(try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)) }
            XCTAssertTrue(called); XCTAssertTrue(s.drain().isEmpty)
            try s.close()
        }
    }
    func testDisconnectStopCannotResetAndOverwriteSuccessorLedger() throws {
        for close in [false, true] {
            let store = IngressStore(), backend = IngressBackend(), s = try setup(store, backend: backend)
            let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: id)
            var called = false
            backend.onStop = {
                backend.onStop = nil; called = true
                do {
                    if close { try s.close() } else { try s.localOperatorResetForNextConnection() }
                    XCTFail("retirement during teardown")
                } catch {}
            }
            s.disconnect()
            XCTAssertTrue(called); XCTAssertFalse(try ack(s, r))
            try s.localOperatorResetForNextConnection()
            let next = try setup(store)
            XCTAssertGreaterThan(next.workEpoch, r.workEpoch); XCTAssertGreaterThan(try store.sequence, r.sequence)
            try next.close()
        }
    }
    func testStoreCallbackCannotPublishAndRollBackSourceSequence() throws {
        let store = IngressStore(), s = try setup(store)
        let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        let before = try store.sequence
        var called = false
        store.beforeSave = {
            store.beforeSave = nil; called = true
            XCTAssertThrowsError(try s.publishObservation(t, kind: "speech.start", payload: .record([
                ("utterance", .text(String(repeating: "2", count: 32))), ("position_ms", .unsigned(0))])))
        }
        try start(s, t)
        XCTAssertTrue(called); XCTAssertEqual(try store.sequence, before + 1)
        XCTAssertEqual(s.drain().count, 1)
        try s.close()
    }
    func testCloseInsideSaveCannotClaimDurableSuccess() throws {
        let store = IngressStore(), s = try setup(store)
        store.beforeSave = { store.beforeSave = nil; XCTAssertThrowsError(try s.close()) }
        XCTAssertThrowsError(try s.reserveSourceIncarnation())
        let next = try setup(store); XCTAssertFalse(next.isKilled); try next.close()
    }
    func testOtherOwnerEpochFenceCannotStrandNativePendingSlots() throws {
        let other = "coglet:" + String(repeating: "c", count: 64), s = try setup(IngressStore(), other: other)
        let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        let b = try s.openNativeObservationSession(owner: other, epoch: s.grantEpoch), epoch = s.workEpoch
        for n in 1...4 {
            let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: epoch, turn: id)
            XCTAssertTrue(try ack(s, r, call: String(format: "%032x", n)))
        }
        s.closeNativeObservationSession(b)
        XCTAssertFalse(try s.settleNativeSpeechWork(t, expectedEpoch: epoch, turn: id, call: id))
        let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: id)
        XCTAssertTrue(try ack(s, r)); try s.close()
    }
    func testKillInsideSaveCannotPublishTheFencedObservation() throws {
        let store = IngressStore(), s = try setup(store)
        let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        store.beforeSave = { store.beforeSave = nil; XCTAssertThrowsError(try s.kill(reason: "test")); XCTAssertTrue(s.drain().isEmpty) }
        XCTAssertThrowsError(try s.publishObservation(t, kind: "speech.start", payload: .record([
            ("utterance", .text(id)), ("position_ms", .unsigned(0))])))
        XCTAssertTrue(s.drain().isEmpty); try s.close()
    }
    func testLifecycleSaveCannotReturnANativeReservationBeforeItsSnapshotCommits() throws {
        let store = IngressStore(), s = try setup(store)
        let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        let before = try store.sequence
        var rejected = false
        store.beforeSave = {
            store.beforeSave = nil
            XCTAssertThrowsError(try s.associateNativeSpeechWork(t, expectedEpoch: s.workEpoch,
                turn: self.id, call: self.id, name: "face.do"))
            do {
                _ = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: self.id)
                XCTFail("outer save could overwrite the nested burned position")
            } catch {
                rejected = true
                XCTAssertEqual((error as? NativeSurfaceError)?.code, "conflict")
            }
        }
        try s.fenceSpeechWork(t, deliver: false)
        XCTAssertTrue(rejected)
        XCTAssertEqual(try store.sequence, before)
        let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: id)
        XCTAssertEqual(r.sequence, before)
        XCTAssertEqual(try store.sequence, before + 1)
        XCTAssertTrue(try ack(s, r))
        try s.close()
    }
    func testReservationCannotOvertakeAnEventInsideItsPersistenceCallback() throws {
        let store = IngressStore(), s = try setup(store)
        let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        let before = try store.sequence
        var rejected = false
        store.onSave = {
            store.onSave = nil
            do {
                _ = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: self.id)
                XCTFail("an earlier source event is not yet queued")
            } catch {
                rejected = true
                XCTAssertEqual((error as? NativeSurfaceError)?.code, "conflict")
            }
        }
        try start(s, t)
        XCTAssertTrue(rejected)
        XCTAssertEqual(try store.sequence, before + 1); let event = try XCTUnwrap(s.drain().first)
        XCTAssertEqual(try SurfaceWire.decode(event, from: .surface)["body"]?["seq"], .unsigned(before))
        let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: id)
        XCTAssertEqual(r.sequence, before + 1)
        XCTAssertTrue(try ack(s, r))
        try s.close()
    }
    func testQueuedFramesAndSecondReservationCannotOverwriteBarrier() throws {
        let store = IngressStore(), s = try setup(store)
        let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        try start(s, token)
        let before = try store.sequence
        XCTAssertThrowsError(try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id))
        XCTAssertEqual(try store.sequence, before)
        _ = s.drain()
        let r = try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id)
        XCTAssertThrowsError(try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id))
        XCTAssertEqual(try store.sequence, r.sequence + 1)
        XCTAssertThrowsError(try s.associateNativeSpeechWork(token, expectedEpoch: s.workEpoch, turn: id, call: id, name: "face.do"))
        XCTAssertTrue(try ack(s, r))
        try s.close()
    }
    func testAnyInterveningFrameRetiresRatherThanOvertakesNativeIngress() throws {
        for event in ["speech.start", "speech.barge_in"] {
            let s = try setup(IngressStore())
            let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            let r = try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id)
            let payload: CBORValue = event == "speech.start" ? .record([
                ("utterance", .text(id)), ("position_ms", .unsigned(0))]) :
                .record([("utterance", .text(id)), ("stream", .text(id)), ("item", .text(id)),
                         ("played_ms", .unsigned(0)), ("position_ms", .unsigned(0)), ("reflex", .text("ducked"))])
            try CBORCodec.validate(event == "speech.start" ? "speech::speech-start" : "speech::speech-barge-in", payload)
            XCTAssertThrowsError(try s.publishObservation(token, kind: event, payload: payload))
            XCTAssertTrue(s.drain().isEmpty)
            XCTAssertFalse(try ack(s, r))
            XCTAssertThrowsError(try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id))
            try s.close()
        }
    }
    func testMismatchedSourcePositionOrDuplicateAckIsFatal() throws {
        for mismatch in 0...10 {
            let s = try setup(IngressStore())
            let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            let r = try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id)
            if mismatch == 4 {
                XCTAssertTrue(try ack(s, r))
                XCTAssertThrowsError(try ack(s, r))
            } else if mismatch == 5 {
                let other = try setup(IngressStore())
                let t = try other.openNativeObservationSession(owner: owner, epoch: other.grantEpoch)
                let foreign = try other.reserveNativeSpeechIngress(t, expectedEpoch: other.workEpoch, turn: id)
                XCTAssertThrowsError(try ack(s, foreign))
                try other.close()
            } else {
                XCTAssertThrowsError(try ack(s, r, source: mismatch == 0 ? "surface:" + String(repeating: "c", count: 64) : nil,
                    sequence: mismatch == 1 ? r.sequence + 1 : nil,
                    time: mismatch == 2 ? r.logicalTime + 1 : nil,
                    correlation: mismatch == 3 ? String(repeating: "2", count: 32) : nil,
                    owner: mismatch == 6 ? "coglet:" + String(repeating: "c", count: 64) : nil,
                    epoch: mismatch == 7 ? r.workEpoch + 1 : nil,
                    turn: mismatch == 8 ? String(repeating: "3", count: 32) : nil,
                    name: mismatch == 9 ? "face.ask" : "face.do",
                    grantEpoch: mismatch == 10 ? r.grantEpoch + 1 : nil))
            }
            XCTAssertTrue(s.drain().isEmpty)
            XCTAssertFalse(try ack(s, r))
            try s.close()
        }
    }
    func testLifecycleReplacementAndUnknownAdmissionCannotResumeReservation() throws {
        for fence in 0...5 {
            let store = IngressStore(), s = try setup(store)
            let oldEpoch = s.workEpoch
            let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            let r = try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id)
            switch fence {
            case 0: XCTAssertThrowsError(try s.fenceSpeechWork(token))
            case 1: s.closeNativeObservationSession(token)
            case 2: XCTAssertThrowsError(try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch))
            case 3: XCTAssertThrowsError(try s.installGrants([]))
            case 4: XCTAssertThrowsError(try s.kill(reason: "fixture stop"))
            default: s.disconnect()
            }
            XCTAssertFalse(try ack(s, r))
            XCTAssertTrue(s.drain().isEmpty)
            let burned = try store.sequence
            XCTAssertGreaterThan(burned, r.sequence)
            try s.close()

            if fence != 4 {
                let restarted = try setup(store)
                XCTAssertGreaterThan(restarted.workEpoch, oldEpoch)
                XCTAssertThrowsError(try ack(restarted, r))
                try restarted.close()
            }
        }
    }
    func testEmissionRejectsBarrierBeforeSaveAndRejectsDisconnectedContinuation() throws {
        for pending in [false, true] {
            let store = IngressStore(), s = try setup(store)
            let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            if pending { _ = try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id) }
            let before = try store.sequence
            var callbacks = 0
            store.onSave = {
                callbacks += 1
                if callbacks == 1 { s.disconnect() }
            }
            XCTAssertThrowsError(try s.publishObservation(token, kind: "speech.start", payload: .record([
                ("utterance", .text(id)), ("position_ms", .unsigned(0))])))
            store.onSave = nil

            XCTAssertEqual(try store.sequence, pending ? before : before + 1)
            XCTAssertTrue(s.drain().isEmpty)
            XCTAssertFalse(try s.publishObservation(token, kind: "speech.start", payload: .record([
                ("utterance", .text(id)), ("position_ms", .unsigned(0))])))
            try s.close()
        }
    }
    func testSaveFailureAndReentrantDisconnectNeverReturnReservationOrReuseSequence() throws {
        for mode in 0...1 {
            let store = IngressStore(), s = try setup(store)
            let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            let before = try store.sequence
            var first = true
            store.onSave = {
                guard first else { return }; first = false
                if mode == 0 { throw NativeSurfaceError("unavailable") }
                s.disconnect()
            }
            XCTAssertThrowsError(try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id))
            store.onSave = nil
            XCTAssertGreaterThan(try store.sequence, before)
            XCTAssertTrue(s.drain().isEmpty)
            XCTAssertThrowsError(try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id))
            try s.close()
        }
    }
    func testAcknowledgementRechecksCurrentGrantAndObservationAfterClockCallback() throws {
        for mode in 0...1 {
            let store = IngressStore(); var now: UInt64 = 1
            var onClock: (() -> Void)?
            let s = try setup(store, clock: { onClock?(); return now })
            let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: id)
            if mode == 0 { now = 100_000_000 }
            else { onClock = { onClock = nil; s.disconnect() } }
            XCTAssertThrowsError(try ack(s, r))
            XCTAssertTrue(s.drain().isEmpty)
            XCTAssertFalse(try ack(s, r))
            try s.close()
        }
    }
    func testRealProcessLossBurnsReservationAndReopenCannotResume() throws {
#if os(macOS)
        let envKey = "COGLET_TEST_NATIVE_SPEECH_INGRESS_CHILD"
        if let path = ProcessInfo.processInfo.environment[envKey] {
            let root = URL(fileURLWithPath: path)
            let s = try setup(FileSurfaceLedger(directory: root.appendingPathComponent("identity"), newIdentity: true))
            let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            let r = try s.reserveNativeSpeechIngress(t, expectedEpoch: s.workEpoch, turn: id)
            // Synchronization metadata only; FileSurfaceLedger already fsynced.
            try Data("\(r.sequence) \(s.workEpoch)".utf8).write(to: root.appendingPathComponent("ready"), options: .atomic)
            _ = Darwin.kill(getpid(), SIGSTOP)
            _exit(91) // Parent must kill, not resume or cleanly close this SDK.
        }
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("coglet-native-ingress-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let child = Process()
        child.executableURL = URL(fileURLWithPath: "/usr/bin/xcrun")
        child.arguments = ["xctest", "-XCTest", "CogletSurfaceTests.NativeSpeechIngressTests/testRealProcessLossBurnsReservationAndReopenCannotResume",
                           Bundle(for: NativeSpeechIngressTests.self).bundleURL.path]
        var env = ProcessInfo.processInfo.environment; env[envKey] = root.path; child.environment = env
        child.standardOutput = FileHandle.nullDevice; child.standardError = FileHandle.nullDevice
        try child.run()
        defer { if child.isRunning { _ = Darwin.kill(child.processIdentifier, SIGKILL); child.waitUntilExit() } }
        let ready = root.appendingPathComponent("ready"), deadline = Date().addingTimeInterval(15)
        while !FileManager.default.fileExists(atPath: ready.path), child.isRunning, Date() < deadline {
            Thread.sleep(forTimeInterval: 0.02)
        }
        XCTAssertTrue(child.isRunning)
        let fields = try String(contentsOf: ready, encoding: .utf8).split(separator: " ").map { try XCTUnwrap(UInt64($0)) }
        XCTAssertEqual(fields.count, 2)
        XCTAssertEqual(Darwin.kill(child.processIdentifier, SIGKILL), 0)
        child.waitUntilExit()
        XCTAssertEqual(child.terminationReason, .uncaughtSignal)
        XCTAssertEqual(child.terminationStatus, SIGKILL)
        let ledger = try FileSurfaceLedger(directory: root.appendingPathComponent("identity"))
        let raw = try CBORCodec.decodeProfile(ledger.load())
        XCTAssertEqual(raw["sequence"], .unsigned(fields[0] + 1))
        XCTAssertEqual(raw["running"], .boolean(true))
        let reopened = try setup(ledger)
        XCTAssertTrue(reopened.isKilled)
        XCTAssertGreaterThan(reopened.workEpoch, fields[1])
        XCTAssertThrowsError(try reopened.openNativeObservationSession(owner: owner, epoch: reopened.grantEpoch))
        try reopened.close()
#else
        throw XCTSkip("real native SDK process-loss proof requires Mac mini XCTest")
#endif
    }
    func testExpiredGrantRollbackAndSequenceExhaustionFailClosed() throws {
        for mode in 0...2 {
            let store = IngressStore(); var now: UInt64 = 1
            let s = try setup(store, clock: { now })
            let token = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            if mode == 0 {
                now = 100_000_000
            } else if mode == 1 {
                now = 0
            } else {
                // Fixture-only allocator exhaustion, not a deployment reset.
                try s.close()
                let original = try CBORCodec.decodeProfile(store.bytes)
                guard case .map(let entries) = original else { return XCTFail("map") }
                store.bytes = try CBORCodec.encodeProfile(.map(entries.map {
                    $0.key == "sequence" ? CBORMapEntry($0.key, .unsigned(UInt64.max)) : $0
                }))
                let full = try setup(store, clock: { now })
                let t = try full.openNativeObservationSession(owner: owner, epoch: full.grantEpoch)
                XCTAssertThrowsError(try full.reserveNativeSpeechIngress(t, expectedEpoch: full.workEpoch, turn: id))
                XCTAssertTrue(full.drain().isEmpty)
                try full.close(); continue
            }
            XCTAssertThrowsError(try s.reserveNativeSpeechIngress(token, expectedEpoch: s.workEpoch, turn: id))
            XCTAssertTrue(s.drain().isEmpty)
            try s.close()
        }
    }
}

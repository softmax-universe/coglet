import XCTest
import Foundation
import CogletTypes
@testable import CogletSurface

private final class OwnerLedger: SurfaceLedgerStore {
    var bytes: [UInt8] = [0xa0]
    var failSave = false
    func load() throws -> [UInt8] { bytes }
    func save(_ bytes: [UInt8]) throws {
        if failSave { throw NativeSurfaceError("unavailable") }
        self.bytes = bytes
    }
}
private final class OwnerBackend: SurfaceNativeBackend {
    var onStop: (() -> Void)?
    func preflight(action: CBORValue, now: UInt64) throws {}
    func begin(action: CBORValue, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? { XCTFail("no native effects"); return nil }
    func read(operation: String, args: CBORValue, owner: String, now: UInt64) throws -> CBORValue { .map([]) }
    func stop(owner: String?) { onStop?() }
}

/// A bounded local recipient fixture, NOT InstalledBrowserProvider/Rust WAL or
/// provider qualification. It actually decodes/consumes earlier SDK frames and
/// commits its own metadata file before replying; send-only mode NEVER acks.
private final class OwnerRecipient {
    let root: URL
    var consumed: [UInt64] = []
    var admitted: NativeBrowserSpeechMetadata?
    var terminalKnown = false
    var sendOnly = false
    var mismatch = false
    var fences = 0
    var beforeAdmit: (() -> Void)?
    var beforeBarrierAck: (() -> Void)?
    var foreign: NativeBrowserControlIncarnation?
    init() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("native-owner-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
    }
    deinit { try? FileManager.default.removeItem(at: root) }
    func channel() -> NativeBrowserOriginalControlChannel {
        NativeBrowserOriginalControlChannel(barrier: { incarnation, position, frames in
            for bytes in frames {
                let frame = try SurfaceWire.decode(bytes, from: .surface)
                if let seq = frame["body"]?["seq"]?.uintValue { self.consumed.append(seq) }
            }
            guard !self.sendOnly else { throw NativeSurfaceError("unavailable") }
            self.beforeBarrierAck?()
            return NativeBrowserSourceAck(incarnation: self.foreign ?? incarnation, position: position)
        }, admit: { incarnation, r in
            self.beforeAdmit?()
            let m = NativeBrowserSpeechMetadata(source: r.source, owner: r.owner,
                grantEpoch: r.grantEpoch, sequence: r.sequence, logicalTime: r.logicalTime,
                correlationID: r.correlationID, turn: r.turn, call: String(repeating: "2", count: 32),
                workEpoch: r.workEpoch, name: self.mismatch ? "face.ask" : "face.do")
            // Actual fixture commit before returning metadata. Not a Rust WAL.
            try Data("\(m.source) \(m.sequence) \(m.call)".utf8).write(to: self.root.appendingPathComponent("admitted"), options: .atomic)
            self.admitted = m
            return NativeBrowserSpeechAck(incarnation: incarnation, metadata: m)
        }, terminal: { incarnation in
            guard self.terminalKnown, let m = self.admitted else { return nil }
            return NativeBrowserSpeechAck(incarnation: incarnation, metadata: m)
        }, fence: { self.fences += 1 })
    }
}
final class NativeBrowserSpeechOwnerTests: XCTestCase {
    let source = "surface:" + String(repeating: "a", count: 64)
    let owner = "coglet:" + String(repeating: "b", count: 64)
    let turn = String(repeating: "1", count: 32)
    private func setup(store: OwnerLedger = OwnerLedger(), backend: OwnerBackend = OwnerBackend(),
               correlation: (() -> String)? = nil, clock: @escaping () -> UInt64 = { 0 }) throws -> (SurfaceSession, NativeObservationToken) {
        let ops = SurfaceOperation.builtins.filter { $0.entry == "speech.work" || $0.entry == "speech.control" }
        let s = try SurfaceSession(identity: source, boundCoglets: [owner], operations: ops,
            store: store, backend: backend, initialGrants: [.init(coglet: owner,
                operations: Set(ops.map(\.name)), resources: ["audio.mic", "audio.speaker"], expires: 1_000_000)],
            clock: clock, correlation: { correlation?() ?? String(repeating: "1", count: 32) })
        try s.start(); _ = s.drain()
        try s.receive(SurfaceWire.encode(.message("hello_reply", .record([
            ("selection", .record([("version", .text("0.1"))])), ("correlation_id", .text(turn))])), from: .runtime))
        _ = s.drain()
        return (s, try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch))
    }
    func start(_ s: SurfaceSession, _ t: NativeObservationToken, id: String? = nil) throws {
        XCTAssertTrue(try s.publishObservation(t, kind: "speech.start", payload: .record([
            ("utterance", .text(id ?? turn)), ("position_ms", .unsigned(0))])))
    }
    func testConsumesEarlierFrameBeforeReservationAndSettlesOnlyKnownTerminal() throws {
        let (s, t) = try setup(), peer = try OwnerRecipient()
        let o = try NativeBrowserSpeechIngressOwner(session: s, token: t, channel: peer.channel())
        try start(s, t)
        try o.admitOriginalCall(turn: turn)
        XCTAssertEqual(peer.consumed.count, 1)
        XCTAssertEqual(peer.admitted!.sequence, peer.consumed[0] + 1)
        XCTAssertTrue(FileManager.default.fileExists(atPath: peer.root.appendingPathComponent("admitted").path))
        XCTAssertFalse(try o.reconcileTerminal()); XCTAssertTrue(s.drain().isEmpty)
        peer.terminalKnown = true
        XCTAssertTrue(try o.reconcileTerminal()); XCTAssertTrue(s.drain().isEmpty)
        XCTAssertThrowsError(try o.reconcileTerminal(), "duplicate terminal cannot be republished")
        XCTAssertEqual(peer.fences, 1); try s.close()
    }
    func testEmptyQueueAndSuccessfulSendAreNotRecipientAcknowledgement() throws {
        let store = OwnerLedger(), (s, t) = try setup(store: store), peer = try OwnerRecipient()
        peer.sendOnly = true
        let o = try NativeBrowserSpeechIngressOwner(session: s, token: t, channel: peer.channel())
        let before = try CBORCodec.decodeProfile(store.bytes)["sequence"]
        XCTAssertThrowsError(try o.admitOriginalCall(turn: turn))
        XCTAssertNil(peer.admitted); XCTAssertEqual(peer.fences, 1)
        XCTAssertEqual(try CBORCodec.decodeProfile(store.bytes)["sequence"], before)
        XCTAssertThrowsError(try o.admitOriginalCall(turn: turn)); try s.close()
    }
    func testForeignIncarnationCannotAdmit() throws {
        let (s, t) = try setup(), peer = try OwnerRecipient(), other = try OwnerRecipient()
        peer.foreign = other.channel().incarnation
        let o = try NativeBrowserSpeechIngressOwner(session: s, token: t, channel: peer.channel())
        XCTAssertThrowsError(try o.admitOriginalCall(turn: turn)); XCTAssertNil(peer.admitted)
        XCTAssertEqual(peer.fences, 1); try s.close()
    }
    func testPostWALMismatchFencesBeforeSDKStop() throws {
        let backend = OwnerBackend(), (s, t) = try setup(backend: backend), peer = try OwnerRecipient()
        peer.mismatch = true
        let o = try NativeBrowserSpeechIngressOwner(session: s, token: t, channel: peer.channel())
        backend.onStop = { XCTAssertEqual(peer.fences, 1) }
        XCTAssertThrowsError(try o.admitOriginalCall(turn: turn)); XCTAssertNotNil(peer.admitted)
        XCTAssertTrue(s.drain().isEmpty); try s.close()
    }
    func testInnerSDKSaveFailureFencesBeforeDisconnectStop() throws {
        let store = OwnerLedger(), backend = OwnerBackend()
        let (s, t) = try setup(store: store, backend: backend), peer = try OwnerRecipient()
        let o = try NativeBrowserSpeechIngressOwner(session: s, token: t, channel: peer.channel())
        backend.onStop = { XCTAssertEqual(peer.fences, 1) }
        store.failSave = true
        XCTAssertThrowsError(try o.admitOriginalCall(turn: turn)); XCTAssertNil(peer.admitted)
        XCTAssertEqual(peer.fences, 1); store.failSave = false; try s.close()
    }
    func testCallbackCannotMoveSourcePositionAfterBarrierEvenIfItDrains() throws {
        var callback: (() -> Void)?
        let (s, t) = try setup(correlation: { callback?(); return String(repeating: "1", count: 32) })
        let peer = try OwnerRecipient(), o = try NativeBrowserSpeechIngressOwner(session: s, token: t, channel: peer.channel())
        callback = { callback = nil; try? self.start(s, t); _ = s.drain() }
        XCTAssertThrowsError(try o.admitOriginalCall(turn: turn))
        XCTAssertNil(peer.admitted); XCTAssertEqual(peer.fences, 1); try s.close()
    }
    func testLifecycleReplacementAtBarrierCannotReachNativeAdmission() throws {
        let (s, t) = try setup(), peer = try OwnerRecipient()
        let o = try NativeBrowserSpeechIngressOwner(session: s, token: t, channel: peer.channel())
        peer.beforeBarrierAck = { _ = try? s.openNativeObservationSession(owner: self.owner, epoch: s.grantEpoch) }
        XCTAssertThrowsError(try o.admitOriginalCall(turn: turn)); XCTAssertNil(peer.admitted)
        XCTAssertEqual(peer.fences, 1); try s.close()
    }
    func testSDKLifecycleAutomaticallyFencesOriginalBeforeBackendAndNoReplay() throws {
        for control in 0..<6 {
            var time: UInt64 = 0
            let backend = OwnerBackend(), (s, t) = try setup(backend: backend, clock: { time })
            let peer = try OwnerRecipient()
            let o = try NativeBrowserSpeechIngressOwner(session: s, token: t, channel: peer.channel())
            try o.admitOriginalCall(turn: turn)
            backend.onStop = { XCTAssertEqual(peer.fences, 1, "native publication first for control \(control)") }
            switch control {
            case 0: s.closeNativeObservationSession(t)
            case 1: _ = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
            case 2: try s.installGrants([])
            case 3: try s.kill(reason: "operator stop")
            case 4: try s.fenceSpeechWork(t)
            default: time = 1_000_000; try s.tick()
            }
            XCTAssertEqual(peer.fences, 1)
            peer.terminalKnown = true
            XCTAssertThrowsError(try o.reconcileTerminal())
            XCTAssertThrowsError(try o.admitOriginalCall(turn: turn))
            try s.close()
        }
    }
    func testExplicitInvalidationAndUnexpectedSDKDisconnectFenceOnceNoReplay() throws {
        for explicit in [false, true] {
            let backend = OwnerBackend(), (s, t) = try setup(backend: backend), peer = try OwnerRecipient()
            let o = try NativeBrowserSpeechIngressOwner(session: s, token: t, channel: peer.channel())
            backend.onStop = { XCTAssertEqual(peer.fences, 1) }
            if explicit { o.invalidate() } else { s.disconnect() }
            o.invalidate()
            XCTAssertEqual(peer.fences, 1); XCTAssertThrowsError(try o.admitOriginalCall(turn: turn))
            XCTAssertThrowsError(try o.reconcileTerminal()); try s.close()
        }
    }
}

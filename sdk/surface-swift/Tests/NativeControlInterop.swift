// Loaded into the Rust signed/TLS test PROCESS, not a pointer-passing subprocess.
// Exercises the production Swift SDK/adapter against the real Rust function table.
import Foundation
import CogletSurface
import CogletTypes

private final class Ledger: SurfaceLedgerStore {
    var bytes: [UInt8] = [0xa0]
    func load() throws -> [UInt8] { bytes }
    func save(_ bytes: [UInt8]) throws { self.bytes = bytes }
}
private final class Backend: SurfaceNativeBackend {
    func preflight(action: CBORValue, now: UInt64) throws {}
    func begin(action: CBORValue, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? { throw SurfaceFailure.closed }
    func read(operation: String, args: CBORValue, owner: String, now: UInt64) throws -> CBORValue { throw SurfaceFailure.closed }
    func stop(owner: String?) {}
}

nonisolated(unsafe) private var retained: NativeBrowserSpeechIngressOwner?

@_cdecl("coglet_swift_original_control_fixture")
public func fixture(_ context: UnsafeMutableRawPointer, _ request: NativeBrowserRustControlPeer.Request,
                    _ fence: NativeBrowserRustControlPeer.Control, _ release: NativeBrowserRustControlPeer.Control,
                    _ source: UnsafePointer<CChar>, _ owner: UnsafePointer<CChar>) -> Int32 {
    do {
        let source = String(cString: source), owner = String(cString: owner)
        let peer = try NativeBrowserRustControlPeer(version: 1, context: context,
            request: request, fence: fence, release: release)
        let ops = SurfaceOperation.builtins.filter { $0.entry == "speech.work" || $0.entry == "speech.control" }
        let s = try SurfaceSession(identity: source, boundCoglets: [owner], operations: ops,
            store: Ledger(), backend: Backend(), initialGrants: [.init(coglet: owner,
                operations: Set(ops.map(\.name)), resources: ["audio.mic", "audio.speaker"], expires: 60_000_000)],
            clock: { 100 })
        try s.start()
        try peer.consume(s.drain(), session: s) // real runtime hello_reply
        try peer.consume(s.drain(), session: s) // real runtime capabilities/grants
        let t = try s.openNativeObservationSession(owner: owner, epoch: s.grantEpoch)
        let channel = try peer.makeChannel(session: s)
        let ingress = try NativeBrowserSpeechIngressOwner(session: s, token: t, channel: channel)
        let turn = String(repeating: "2", count: 32)
        guard try s.publishObservation(t, kind: "speech.start", payload: .record([
            ("utterance", .text(turn)), ("position_ms", .unsigned(0))])) else { return 2 }
        // Previously drained frames must also be consumed by this original peer.
        try peer.consume(s.drain(), session: s)
        try ingress.admitOriginalCall(turn: turn)
        guard !(try ingress.reconcileTerminal()), s.drain().isEmpty else { return 3 }
        retained = ingress // Original SDK/session/channel remain alive for host progress.
        return 0
    } catch {
        // No raw provider, request or native error is printed.
        return 1
    }
}

@_cdecl("coglet_swift_original_control_stage")
public func stage(_ action: Int32) -> Int32 {
    guard let ingress = retained else { return 1 }
    defer { retained = nil }
    do {
        if action == 1 {
            guard try ingress.reconcileTerminal() else { return 2 }
            guard !(try ingress.reconcileTerminal()) else { return 3 }
        } else {
            guard !(try ingress.reconcileTerminal()) else { return 2 }
            ingress.invalidate()
        }
        do { try ingress.admitOriginalCall(turn: String(repeating: "2", count: 32)); return 4 } catch {}
        ingress.invalidate()
        return 0
    } catch { ingress.invalidate(); return 5 }
}

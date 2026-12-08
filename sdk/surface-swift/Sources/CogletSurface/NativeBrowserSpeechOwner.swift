import Foundation

/// A source-position barrier, NOT queue emptiness or authority. Only Session can
/// capture it. The recipient must consume every earlier frame before acking it.
public struct NativeSpeechSourcePosition: Equatable, Sendable {
    public let source: String
    public let nextSequence: UInt64
    public let grantEpoch: UInt64
    public let workEpoch: UInt64
    let custody: UUID
}

/// Local object identity of one authenticated original control connection. Never
/// serialize this object, obtain it from a provider payload, or reuse it after
/// reconnect. The channel's closures must retain the actual original native peer.
public final class NativeBrowserControlIncarnation {
    fileprivate init() {}
}

/// Metadata read by the trusted host from the recipient's source-position ack.
/// A successful socket send, flush, empty queue or echoed request is NOT this ack.
public struct NativeBrowserSourceAck {
    public let incarnation: NativeBrowserControlIncarnation
    public let position: NativeSpeechSourcePosition
    public init(incarnation: NativeBrowserControlIncarnation, position: NativeSpeechSourcePosition) {
        self.incarnation = incarnation; self.position = position
    }
}

/// Exact NativeBrowserSpeechWork returned by InstalledBrowserProvider after WAL
/// admission, or by that same original owner's terminal reconciliation. No args,
/// provider output, private page material, or caller-supplied success lives here.
public struct NativeBrowserSpeechMetadata: Equatable {
    public let source: String
    public let owner: String
    public let grantEpoch: UInt64
    public let sequence: UInt64
    public let logicalTime: UInt64
    public let correlationID: String
    public let turn: String
    public let call: String
    public let workEpoch: UInt64
    public let name: String
    public init(source: String, owner: String, grantEpoch: UInt64, sequence: UInt64,
                logicalTime: UInt64, correlationID: String, turn: String, call: String,
                workEpoch: UInt64, name: String) {
        self.source = source; self.owner = owner; self.grantEpoch = grantEpoch
        self.sequence = sequence; self.logicalTime = logicalTime; self.correlationID = correlationID
        self.turn = turn; self.call = call; self.workEpoch = workEpoch; self.name = name
    }
}

public struct NativeBrowserSpeechAck {
    public let incarnation: NativeBrowserControlIncarnation
    public let metadata: NativeBrowserSpeechMetadata
    public init(incarnation: NativeBrowserControlIncarnation, metadata: NativeBrowserSpeechMetadata) {
        self.incarnation = incarnation; self.metadata = metadata
    }
}

/// Trusted-local injectable boundary implementation, not a new wire protocol.
/// No default, send-only adapter or Foundation provider writer is provided.
/// Each closure MUST address the same authenticated original runtime/provider:
/// - barrier: deliver supplied frames and wait for actual recipient consumption;
///   cover previously drained frames too, not merely this array.
/// - admit: consume the native TLS owner's original call once and return exact
///   post-WAL NativeBrowserSpeechWork metadata, never reconstructed request fields.
/// - terminal: return metadata only after the original native owner knows terminal
///   final-writer custody. nil means no known terminal, NOT success.
/// - fence: synchronously disable original runtime/provider publication and destroy
///   pending writer state before returning. No Task, reconnect, drain or replay.
/// Calls are finite/blocking on the same serialized control owner as Session,
/// never on an audio thread, never holding an effect permit across an await.
public final class NativeBrowserOriginalControlChannel {
    public let incarnation = NativeBrowserControlIncarnation()
    private let barrierBody: (NativeBrowserControlIncarnation, NativeSpeechSourcePosition, [[UInt8]]) throws -> NativeBrowserSourceAck
    private let admitBody: (NativeBrowserControlIncarnation, NativeSpeechIngressReservation) throws -> NativeBrowserSpeechAck
    private let terminalBody: (NativeBrowserControlIncarnation) throws -> NativeBrowserSpeechAck?
    private let fenceBody: () -> Void
    private(set) var fenced = false
    private var claimed = false

    fileprivate func claimOriginalOwner() throws {
        guard !claimed, !fenced else { throw SurfaceFailure.closed }
        claimed = true
    }

    public init(barrier: @escaping (NativeBrowserControlIncarnation, NativeSpeechSourcePosition, [[UInt8]]) throws -> NativeBrowserSourceAck,
                admit: @escaping (NativeBrowserControlIncarnation, NativeSpeechIngressReservation) throws -> NativeBrowserSpeechAck,
                terminal: @escaping (NativeBrowserControlIncarnation) throws -> NativeBrowserSpeechAck?,
                fence: @escaping () -> Void) {
        barrierBody = barrier; admitBody = admit; terminalBody = terminal; fenceBody = fence
    }
    fileprivate func barrier(_ position: NativeSpeechSourcePosition, frames: [[UInt8]]) throws {
        guard !fenced else { throw SurfaceFailure.closed }
        let ack = try barrierBody(incarnation, position, frames)
        guard !fenced, ack.incarnation === incarnation, ack.position == position else { throw SurfaceFailure.closed }
    }
    fileprivate func admit(_ reservation: NativeSpeechIngressReservation) throws -> NativeBrowserSpeechMetadata {
        guard !fenced else { throw SurfaceFailure.closed }
        let ack = try admitBody(incarnation, reservation)
        guard !fenced, ack.incarnation === incarnation else { throw SurfaceFailure.closed }
        return ack.metadata
    }
    fileprivate func terminal() throws -> NativeBrowserSpeechMetadata? {
        guard !fenced else { throw SurfaceFailure.closed }
        let ack = try terminalBody(incarnation)
        guard !fenced else { throw SurfaceFailure.closed }
        guard let ack else { return nil }
        guard ack.incarnation === incarnation else { throw SurfaceFailure.closed }
        return ack.metadata
    }
    fileprivate func fence() {
        guard !fenced else { return }
        fenced = true // Prevent owner reentry before invoking native teardown.
        fenceBody()
    }
}

/// Composes real Session reservation/association/settlement. Construction creates
/// no grants, provider connection or consumer. Only install after authenticating
/// the original peer. The host must call invalidate BEFORE every speech lifecycle
/// replacement/Stop/revoke/mode change, including paths outside this object.
/// Session's fatal disconnect is additionally hooked so inner guarded failures
/// cannot stop the SDK before the native publication fence.
public final class NativeBrowserSpeechIngressOwner {
    private let session: SurfaceSession
    private let token: NativeObservationToken
    private let epoch: UInt64
    private let custody: UUID
    private let channel: NativeBrowserOriginalControlChannel
    private var pending: [String: NativeBrowserSpeechMetadata] = [:]
    private var busy = false
    private var closed = false
    private var ownsChannel = false

    public init(session: SurfaceSession, token: NativeObservationToken,
                channel: NativeBrowserOriginalControlChannel) throws {
        self.session = session; self.token = token; self.channel = channel
        epoch = session.workEpoch; custody = session.egressCustody
        try channel.claimOriginalOwner()
        ownsChannel = true
        do { try session.installNativeIngressDisconnectFence { channel.fence() } }
        catch { channel.fence(); throw error }
    }

    /// No args or result parameter: only the original native TLS owner may obtain
    /// provider bytes and admit them. This call never emits work_intent/work_done.
    public func admitOriginalCall(turn: String) throws {
        try perform {
            let position = try session.nativeSpeechSourcePosition()
            try channel.barrier(position, frames: session.drain())
            try checkCurrent()
            let r = try session.reserveNativeSpeechIngress(token, expectedEpoch: epoch,
                turn: turn, recipientPosition: position)
            let m = try channel.admit(r)
            try checkCurrent()
            // Check BEFORE Session.acknowledge, whose guarded mismatch disconnects.
            guard m.source == r.source, m.owner == r.owner, m.grantEpoch == r.grantEpoch,
                  m.sequence == r.sequence, m.logicalTime == r.logicalTime,
                  m.correlationID == r.correlationID, m.turn == r.turn,
                  m.workEpoch == r.workEpoch, m.name == "face.do", pending[m.call] == nil else {
                throw SurfaceFailure.protocolViolation("original native admission metadata mismatch")
            }
            guard try session.acknowledgeNativeSpeechIngress(r, owner: m.owner, workEpoch: m.workEpoch,
                grantEpoch: m.grantEpoch, source: m.source, sequence: m.sequence,
                logicalTime: m.logicalTime, correlationID: m.correlationID,
                turn: m.turn, call: m.call, name: m.name) else { throw SurfaceFailure.closed }
            pending[m.call] = m
        }
    }

    /// Drains one authenticated original terminal, not a caller-supplied result.
    /// Returns false only when the recipient has no known terminal yet.
    @discardableResult public func reconcileTerminal() throws -> Bool {
        var settled = false
        try perform {
            guard let m = try channel.terminal() else { return }
            try checkCurrent()
            guard pending[m.call] == m else { throw SurfaceFailure.protocolViolation("foreign native terminal") }
            guard try session.settleNativeSpeechWork(token, expectedEpoch: epoch, turn: m.turn, call: m.call) else {
                throw SurfaceFailure.closed
            }
            pending.removeValue(forKey: m.call); settled = true
        }
        return settled
    }

    public func invalidate() {
        closed = true
        channel.fence() // Required synchronous native fence BEFORE Session teardown.
        session.disconnect()
        pending.removeAll()
    }
    private func checkCurrent() throws {
        guard !closed, !channel.fenced, session.workEpoch == epoch, session.egressCustody == custody else {
            throw SurfaceFailure.closed
        }
    }
    private func perform(_ body: () throws -> Void) throws {
        do {
            try checkCurrent()
            guard !busy else { throw NativeSurfaceError("conflict") }
            busy = true; defer { busy = false }
            try body()
            try checkCurrent()
        } catch { invalidate(); throw error }
    }
    deinit { if ownsChannel { channel.fence(); session.disconnect() } }
}

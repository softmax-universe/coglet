import Foundation

/// ABI-1 function table handed off by NativeBrowserOriginalControlPeer::handoff.
/// These are native capability pointers, NOT addresses obtained over a wire or
/// from a provider payload. The trusted host keeps the originating runtime image
/// loaded and transfers context exactly once. No symbol fallback or RPC adoption.
public final class NativeBrowserRustControlPeer {
    public typealias Request = @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<UInt8>?, Int,
        UnsafeMutablePointer<UInt8>?, Int, UnsafeMutablePointer<Int>?) -> Int32
    public typealias Control = @convention(c) (UnsafeMutableRawPointer?) -> Void
    private let context: UnsafeMutableRawPointer
    private let requestBody: Request
    private let fenceBody: Control
    private let releaseBody: Control
    private var closed = false
    private var claimed = false
    private var busy = false

    /// Ownership transfers only on success; release destroys the original native
    /// context, so passing it to another peer afterwards is invalid native usage.
    public init(version: UInt32, context: UnsafeMutableRawPointer,
                request: @escaping Request, fence: @escaping Control, release: @escaping Control) throws {
        guard version == 1 else { throw SurfaceFailure.unauthenticated }
        self.context = context; requestBody = request; fenceBody = fence; releaseBody = release
    }

    /// All previously drained SDK frames MUST use this same FIFO owner. An empty
    /// queue is not a barrier. Runtime replies remain on the ordinary SDK path.
    public func consume(_ frames: [[UInt8]], session: SurfaceSession) throws {
        try replies(call(Frames(op: "frames", frames: frames.map(hex))), session: session)
    }

    public func makeChannel(session: SurfaceSession) throws -> NativeBrowserOriginalControlChannel {
        guard !claimed, !closed else { throw SurfaceFailure.closed }
        claimed = true
        return NativeBrowserOriginalControlChannel(barrier: { [self, weak session] incarnation, position, frames in
            guard let session else { fence(); throw SurfaceFailure.closed }
            let p = Position(source: position.source, next_sequence: position.nextSequence,
                grant_epoch: position.grantEpoch, work_epoch: position.workEpoch)
            try replies(call(Barrier(op: "barrier", position: p, frames: frames.map(hex))), session: session)
            return NativeBrowserSourceAck(incarnation: incarnation, position: position)
        }, admit: { [self] incarnation, r in
            let data = try call(Admission(op: "admit", source: r.source, owner: r.owner,
                grant_epoch: r.grantEpoch, work_epoch: r.workEpoch, sequence: r.sequence,
                logical_time: r.logicalTime, correlation_id: r.correlationID, turn: r.turn))
            return NativeBrowserSpeechAck(incarnation: incarnation, metadata: try metadata(data))
        }, terminal: { [self] incarnation in
            let data = try call(Operation(op: "terminal"))
            if data == Data("null".utf8) { return nil }
            return NativeBrowserSpeechAck(incarnation: incarnation, metadata: try metadata(data))
        }, fence: { [self] in fence() })
    }

    /// Blocking native fence: original provider shutdown + runtime disconnect
    /// finish BEFORE returning, with no Task, drain, reconnect or deferred flush.
    public func fence() {
        guard !closed else { return }
        closed = true
        fenceBody(context)
    }
    private func call<T: Encodable>(_ value: T) throws -> Data {
        do {
            guard !closed, !busy else { throw SurfaceFailure.closed }
            busy = true; defer { busy = false }
            let bytes = [UInt8](try JSONEncoder().encode(value))
            guard !bytes.isEmpty, bytes.count <= 1_048_576 else { throw SurfaceFailure.invalidFrame }
            var output = [UInt8](repeating: 0, count: 16_384), written = 0
            let status = bytes.withUnsafeBufferPointer { input in
                output.withUnsafeMutableBufferPointer { out in
                    requestBody(context, input.baseAddress, input.count, out.baseAddress, out.count, &written)
                }
            }
            guard status == 0, written > 0, written <= output.count else { throw SurfaceFailure.closed }
            return Data(output.prefix(written))
        } catch { fence(); throw error }
    }
    private func replies(_ data: Data, session: SurfaceSession) throws {
        do {
            let reply = try JSONDecoder().decode(Reply.self, from: data)
            guard reply.frames.count <= 128 else { throw SurfaceFailure.invalidFrame }
            for raw in reply.frames { try session.receive(unhex(raw)) }
        } catch { fence(); throw error }
    }
    private func metadata(_ data: Data) throws -> NativeBrowserSpeechMetadata {
        do {
            let m = try JSONDecoder().decode(Metadata.self, from: data)
            return NativeBrowserSpeechMetadata(source: m.source, owner: m.owner,
                grantEpoch: m.grant_epoch, sequence: m.sequence, logicalTime: m.logical_time,
                correlationID: m.correlation_id, turn: m.turn, call: m.call,
                workEpoch: m.work_epoch, name: m.name)
        } catch { fence(); throw error }
    }
    private func hex(_ bytes: [UInt8]) -> String { bytes.map { String(format: "%02x", $0) }.joined() }
    private func unhex(_ raw: String) throws -> [UInt8] {
        let bytes = Array(raw.utf8)
        guard bytes.count % 2 == 0, bytes.count <= SurfaceWire.maximumFrame * 2 else { throw SurfaceFailure.invalidFrame }
        func nibble(_ b: UInt8) throws -> UInt8 {
            switch b {
            case 48...57: return b - 48
            case 97...102: return b - 87
            default: throw SurfaceFailure.invalidFrame
            }
        }
        return try stride(from: 0, to: bytes.count, by: 2).map { try nibble(bytes[$0]) * 16 + nibble(bytes[$0 + 1]) }
    }
    deinit { fence(); releaseBody(context) }
}
private struct Operation: Encodable { let op: String }
private struct Frames: Encodable { let op: String; let frames: [String] }
private struct Position: Encodable {
    let source: String; let next_sequence: UInt64; let grant_epoch: UInt64; let work_epoch: UInt64
}
private struct Barrier: Encodable { let op: String; let position: Position; let frames: [String] }
private struct Admission: Encodable {
    let op: String; let source: String; let owner: String; let grant_epoch: UInt64
    let work_epoch: UInt64; let sequence: UInt64; let logical_time: UInt64
    let correlation_id: String; let turn: String
}
private struct Reply: Decodable { let frames: [String] }
private struct Metadata: Decodable {
    let source: String; let owner: String; let grant_epoch: UInt64; let work_epoch: UInt64
    let sequence: UInt64; let logical_time: UInt64; let correlation_id: String
    let turn: String; let call: String; let name: String
}

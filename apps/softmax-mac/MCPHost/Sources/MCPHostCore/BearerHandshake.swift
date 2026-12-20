import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Incremental token preface for an already identity-verified private UDS peer.
/// Never blocks the protocol/AppKit queue and never extends its absolute deadline
/// when a peer trickles bytes. Descriptor custody stays with the caller.
public final class MCPBearerHandshake {
    private let expected: [UInt8]
    private var received = [UInt8](repeating: 0, count: 32)
    private var offset = 0
    private let deadline: TimeInterval
    public init(token: [UInt8], now: TimeInterval, timeout: TimeInterval = 1) throws {
        guard token.count == 32, timeout.isFinite, timeout > 0 else { throw MCPFailure("invalid_argument") }
        expected = token; deadline = now + timeout
    }
    public func poll(descriptor: Int32, now: TimeInterval) throws -> Bool {
        guard now < deadline else { throw MCPFailure("unauthenticated", "token deadline") }
        while offset < received.count {
            let count = received.withUnsafeMutableBytes {
                recv(descriptor, $0.baseAddress!.advanced(by: offset), 32 - offset, Int32(MSG_DONTWAIT))
            }
            if count < 0 {
                if errno == EAGAIN || errno == EWOULDBLOCK { return false }
                if errno == EINTR { return false }
                throw MCPFailure("unauthenticated")
            }
            guard count > 0 else { throw MCPFailure("unauthenticated") }
            offset += count
        }
        let mismatch = zip(received, expected).reduce(UInt8(0)) { $0 | ($1.0 ^ $1.1) }
        guard mismatch == 0 else { throw MCPFailure("unauthenticated") }
        return true
    }
}

import Foundation
import CogletSurface
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Revocation-only parent custody, NOT authentication or a capability grant.
/// The app retains the sole write end of an anonymous pipe and passes the read
/// end as helper stdin. Parent exit/Disable closes the writer, even when AppKit
/// cannot run shutdown handlers. No heartbeat bytes, credentials or commands
/// travel here. EOF, unexpected data or an IO error permanently closes custody.
///
/// Poll on the helper's control loop, including while native consent is pending.
/// This does not interrupt a blocking OS startup call, nor replace peer signing,
/// PID-bound runtime custody, finite grants or per-call native consent.
public final class MCPParentLifeline {
    private var descriptor: Int32

    /// Duplicate and own a close-on-exec read-only pipe descriptor. Reject a
    /// terminal, regular file, /dev/null or bidirectional socket masquerading as
    /// parent custody. The caller keeps ownership of the original descriptor.
    public init(descriptor source: Int32) throws {
        guard source >= 0 else { throw MCPFailure("permission_denied", "invalid MCP parent lifeline") }
        let owned = fcntl(source, F_DUPFD_CLOEXEC, 3)
        guard owned >= 0 else { throw MCPFailure("unavailable", "MCP parent lifeline unavailable") }
        var info = stat()
        let flags = fcntl(owned, F_GETFL)
        guard fstat(owned, &info) == 0, info.st_mode & S_IFMT == S_IFIFO,
              info.st_uid == getuid(), flags >= 0, flags & O_ACCMODE == O_RDONLY,
              fcntl(owned, F_SETFL, flags | O_NONBLOCK) == 0 else {
            close(owned)
            throw MCPFailure("permission_denied", "invalid MCP parent lifeline")
        }
        descriptor = owned
    }

    /// Only EAGAIN (a live, empty pipe) keeps custody. Never block control/consent
    /// processing on a parent and never restore custody after any failure.
    public func isAlive() -> Bool {
        guard descriptor >= 0 else { return false }
        var byte: UInt8 = 0
        let count = read(descriptor, &byte, 1)
        if count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) { return true }
        close(descriptor); descriptor = -1
        return false
    }

    deinit { if descriptor >= 0 { close(descriptor) } }
}

/// Shared by the actual helper control loop and its starvation regression.
/// Continuous authenticated ingress must not starve owner loss, signals or
/// AppKit consent. Check custody between frames, not only between idle batches.
public enum MCPControlBatch {
    /// Never retain a drained event/partial frame across a later grant tick.
    /// Backpressure is a terminal connection failure, not permission to finish
    /// publishing those bytes after their session custody has been revoked.
    public static func flush(_ connection: SurfaceSocketTransport) throws {
        do {
            guard try connection.flush() else { throw MCPFailure("unavailable", "MCP output backpressure") }
        } catch {
            connection.close()
            throw error
        }
    }
    /// `receiveOne` returns false when no complete frame is ready. A false
    /// result from this method tells the caller to leave its OUTER control loop
    /// and run cleanup, rather than merely finishing the current frame batch.
    public static func drain(parent: MCPParentLifeline?, receiveOne: () throws -> Bool) rethrows -> Bool {
        for _ in 0..<32 {
            guard parent?.isAlive() != false else { return false }
            if try !receiveOne() { break }
        }
        return parent?.isAlive() != false
    }
}

import Foundation
import CogletSurface
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

public struct MCPHistoryStamp: Codable, Equatable, Sendable {
    let device: UInt64
    let inode: UInt64
    let size: Int64
    let modifiedSeconds: Int64
    let modifiedNanos: Int64
    let changedSeconds: Int64
    let changedNanos: Int64
    static func checked(_ fd: Int32) throws -> Self {
        var s = stat()
        guard fstat(fd, &s) == 0, s.st_uid == getuid(), s.st_nlink == 1,
              s.st_mode & mode_t(S_IFMT) == mode_t(S_IFREG), s.st_mode & 0o7777 == 0o600,
              s.st_size > 1, s.st_size <= 268_435_456 else { throw MCPInstalledContext.Failure.invalidInstallation }
        #if canImport(Darwin)
        let modified = s.st_mtimespec, changed = s.st_ctimespec
        #else
        let modified = s.st_mtim, changed = s.st_ctim
        #endif
        return Self(device: UInt64(truncatingIfNeeded: s.st_dev), inode: UInt64(s.st_ino), size: Int64(s.st_size),
                    modifiedSeconds: Int64(modified.tv_sec), modifiedNanos: Int64(modified.tv_nsec),
                    changedSeconds: Int64(changed.tv_sec), changedNanos: Int64(changed.tv_nsec))
    }
}

/// Nonsecret review snapshot, not a capability. Physical history IO is through
/// held descriptors; matching a pathname alone is never sufficient custody.
public struct MCPInstalledLedgerIdentity: Codable, Equatable, Sendable {
    let directoryDevice: UInt64
    let directoryInode: UInt64
    let history: MCPHistoryStamp
    static func checked(directory: Int32, history: Int32) throws -> Self {
        var s = stat()
        guard fstat(directory, &s) == 0, s.st_uid == getuid(),
              s.st_mode & mode_t(S_IFMT) == mode_t(S_IFDIR), s.st_mode & 0o7777 == 0o700 else {
            throw MCPInstalledContext.Failure.invalidInstallation
        }
        return Self(directoryDevice: UInt64(truncatingIfNeeded: s.st_dev), directoryInode: UInt64(s.st_ino), history: try .checked(history))
    }
}

/// App-installed MCP history must already be initialized for its exact identity
/// and pinned catalog. Unlike a new-identity installer, this store never accepts
/// an empty CBOR map, creates a missing directory/history, or follows a symlink.
/// Serialized by SurfaceSession's owner; not a concurrent multiwriter store.
public final class MCPInstalledLedger: SurfaceLedgerStore {
    private let directory: Int32
    private var history: Int32
    private var identity: MCPInstalledLedgerIdentity

    public init(directory url: URL, expected: MCPInstalledLedgerIdentity) throws {
        let directory = open(url.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard directory >= 0 else { throw MCPInstalledContext.Failure.invalidInstallation }
        let history = openat(directory, "ledger.cbor", O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        do {
            guard history >= 0, flock(directory, LOCK_EX | LOCK_NB) == 0,
                  try MCPInstalledLedgerIdentity.checked(directory: directory, history: history) == expected else {
                throw MCPInstalledContext.Failure.invalidInstallation
            }
        } catch { if history >= 0 { close(history) }; close(directory); throw error }
        self.directory = directory; self.history = history; identity = expected
    }
    deinit { close(history); close(directory) }

    public func load() throws -> [UInt8] {
        guard try MCPInstalledLedgerIdentity.checked(directory: directory, history: history) == identity,
              lseek(history, 0, SEEK_SET) == 0 else { throw MCPInstalledContext.Failure.invalidInstallation }
        var bytes = [UInt8](), buffer = [UInt8](repeating: 0, count: 8192)
        while true {
            let n = read(history, &buffer, buffer.count)
            if n < 0 && errno == EINTR { continue }
            guard n >= 0 else { throw MCPInstalledContext.Failure.invalidInstallation }
            if n == 0 { break }
            guard bytes.count + n <= 268_435_456 else { throw MCPInstalledContext.Failure.invalidInstallation }
            bytes.append(contentsOf: buffer.prefix(n))
        }
        guard bytes.count == identity.history.size,
              try MCPInstalledLedgerIdentity.checked(directory: directory, history: history) == identity else {
            throw MCPInstalledContext.Failure.invalidInstallation
        }
        return bytes
    }

    public func save(_ bytes: [UInt8]) throws {
        guard bytes.count > 1, bytes.count <= 268_435_456 else { throw MCPInstalledContext.Failure.invalidInstallation }
        // Refuse substitution of the named history before replacing it. The
        // read descriptor remains held across validation and the complete save.
        let named = openat(directory, "ledger.cbor", O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard named >= 0 else { throw MCPInstalledContext.Failure.invalidInstallation }
        defer { close(named) }
        guard try MCPInstalledLedgerIdentity.checked(directory: directory, history: named) == identity,
              try MCPInstalledLedgerIdentity.checked(directory: directory, history: history) == identity else {
            throw MCPInstalledContext.Failure.invalidInstallation
        }
        let name = ".mcp-ledger-" + UUID().uuidString
        let next = openat(directory, name, O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0o600)
        guard next >= 0 else { throw MCPInstalledContext.Failure.invalidInstallation }
        var retained = false
        defer { if !retained { close(next) }; _ = unlinkat(directory, name, 0) }
        try bytes.withUnsafeBytes { buffer in
            var offset = 0
            while offset < buffer.count {
                let n = write(next, buffer.baseAddress!.advanced(by: offset), buffer.count - offset)
                if n < 0 && errno == EINTR { continue }
                guard n > 0 else { throw MCPInstalledContext.Failure.invalidInstallation }
                offset += n
            }
        }
        guard fsync(next) == 0, renameat(directory, name, directory, "ledger.cbor") == 0,
              fsync(directory) == 0 else { throw MCPInstalledContext.Failure.invalidInstallation }
        let newIdentity = try MCPInstalledLedgerIdentity.checked(directory: directory, history: next)
        close(history); history = next; identity = newIdentity; retained = true
    }
}

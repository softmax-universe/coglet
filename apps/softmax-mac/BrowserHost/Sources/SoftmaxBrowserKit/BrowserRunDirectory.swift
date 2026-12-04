import Foundation
import Darwin

/// `~/Library/Application Support/Softmax/run/` (0700, user-owned) holding the
/// 0600 `browser.sock` Unix domain socket and the 0600 per-session bearer
/// `browser.token`. There is no TCP listener anywhere in the bridge.
public struct BrowserRunDirectory: Sendable, Equatable {
    public let url: URL
    public var socketURL: URL { url.appendingPathComponent("browser.sock") }
    public var tokenURL: URL { url.appendingPathComponent("browser.token") }

    public static let tokenHexLength = 64

    public init(url: URL) { self.url = url }

    public static func defaultDirectory() -> BrowserRunDirectory {
        let base = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/Softmax/run", isDirectory: true)
        return BrowserRunDirectory(url: base)
    }

    /// Creates (if needed) and verifies the run directory: a real directory (not a
    /// symlink), owned by the effective user, mode exactly 0700.
    @discardableResult
    public func prepare() throws -> BrowserRunDirectory {
        let parent = url.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
        if mkdir(url.path, 0o700) != 0 && errno != EEXIST {
            throw BrowserBridgeError.unavailable("cannot create run directory")
        }
        let fd = open(url.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW)
        guard fd >= 0 else { throw BrowserBridgeError.permissionDenied("run directory is not a plain directory") }
        defer { close(fd) }
        var info = stat()
        guard fstat(fd, &info) == 0, (info.st_mode & S_IFMT) == S_IFDIR, info.st_uid == geteuid() else {
            throw BrowserBridgeError.permissionDenied("run directory has wrong owner")
        }
        if (info.st_mode & 0o7777) != 0o700 {
            guard fchmod(fd, 0o700) == 0 else { throw BrowserBridgeError.permissionDenied("cannot restrict run directory") }
        }
        return self
    }

    /// Atomically publishes a fresh token: O_EXCL temp file at 0600, fsync, rename.
    public func writeToken(_ token: String) throws {
        guard Self.isValidToken(token) else { throw BrowserBridgeError.internalError("bad token") }
        let temp = url.appendingPathComponent(".browser.token.\(getpid()).tmp")
        unlink(temp.path)
        let fd = open(temp.path, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0o600)
        guard fd >= 0 else { throw BrowserBridgeError.unavailable("cannot create token file") }
        var committed = false
        defer { close(fd); if !committed { unlink(temp.path) } }
        let bytes = Array(token.utf8)
        var written = 0
        while written < bytes.count {
            let count = bytes[written...].withUnsafeBytes { write(fd, $0.baseAddress, $0.count) }
            if count < 0 { if errno == EINTR { continue }; throw BrowserBridgeError.unavailable("token write failed") }
            written += count
        }
        guard fsync(fd) == 0, rename(temp.path, tokenURL.path) == 0 else {
            throw BrowserBridgeError.unavailable("token publish failed")
        }
        committed = true
    }

    public func removeToken() { unlink(tokenURL.path) }

    /// Reads and validates the token file: regular file, our uid, mode 0600, 64 hex chars.
    public func readToken() throws -> String {
        let fd = open(tokenURL.path, O_RDONLY | O_NOFOLLOW)
        guard fd >= 0 else { throw BrowserBridgeError.unavailable("Softmax is not accepting browser connections") }
        defer { close(fd) }
        var info = stat()
        guard fstat(fd, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG, info.st_uid == geteuid(),
              (info.st_mode & 0o7777) == 0o600, info.st_size == Self.tokenHexLength else {
            throw BrowserBridgeError.permissionDenied("token file rejected")
        }
        var buffer = [UInt8](repeating: 0, count: Self.tokenHexLength)
        var total = 0
        while total < buffer.count {
            let count = buffer[total...].withUnsafeMutableBytes { read(fd, $0.baseAddress, $0.count) }
            if count < 0 { if errno == EINTR { continue }; throw BrowserBridgeError.unavailable("token read failed") }
            if count == 0 { break }
            total += count
        }
        guard total == Self.tokenHexLength, let token = String(bytes: buffer, encoding: .utf8), Self.isValidToken(token) else {
            throw BrowserBridgeError.permissionDenied("token file rejected")
        }
        return token
    }

    public static func isValidToken(_ token: String) -> Bool {
        token.utf8.count == tokenHexLength && token.utf8.allSatisfy { ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x61 && $0 <= 0x66) }
    }

    public static func newToken() throws -> String { try BrowserRandom.hex(bytes: 32) }

    /// Constant-time token comparison.
    public static func tokensEqual(_ a: String, _ b: String) -> Bool {
        let x = Array(a.utf8), y = Array(b.utf8)
        var diff = UInt8(x.count == y.count ? 0 : 1)
        for i in 0..<min(x.count, y.count) { diff |= x[i] ^ y[i] }
        return diff == 0
    }
}

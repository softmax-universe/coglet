import Foundation
import Darwin
import Security

public enum OverlayWorkerFailure: String, Error, Sendable {
    case invalidArgument = "invalid_argument"
    case permissionDenied = "permission_denied"
    case resourceExhausted = "resource_exhausted"
    case deadlineExceeded = "deadline_exceeded"
    case unavailable
}

/// Private helper transport, not the Coglet wire. No guest-supplied paths or executable names.
public enum OverlayWorkerProtocol {
    public static let maxRequest = 65_536
    public static let maxResponse = 64 * 1024 * 1024

    public static func address(_ path: String) throws -> sockaddr_un {
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8) + [0]
        guard bytes.count <= MemoryLayout.size(ofValue: address.sun_path) else {
            throw OverlayWorkerFailure.invalidArgument
        }
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        withUnsafeMutableBytes(of: &address.sun_path) { dst in
            dst.copyBytes(from: bytes)
        }
        return address
    }

    public static func withAddress<T>(_ path: String, _ body: (UnsafePointer<sockaddr>, socklen_t) throws -> T) throws -> T {
        var addr = try address(path)
        return try withUnsafePointer(to: &addr) {
            try $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                try body($0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
    }

    public static func configure(_ fd: Int32) {
        var one: Int32 = 1
        _ = setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        _ = fcntl(fd, F_SETFD, FD_CLOEXEC)
    }

    public static func readExactly(_ fd: Int32, count: Int) throws -> Data {
        var data = Data(count: count)
        try data.withUnsafeMutableBytes { raw in
            var offset = 0
            while offset < count {
                let n = Darwin.read(fd, raw.baseAddress!.advanced(by: offset), count - offset)
                if n < 0 && errno == EINTR { continue }
                guard n > 0 else { throw OverlayWorkerFailure.unavailable }
                offset += n
            }
        }
        return data
    }

    public static func writeAll(_ fd: Int32, _ data: Data) throws {
        try data.withUnsafeBytes { raw in
            var offset = 0
            while offset < raw.count {
                let n = Darwin.write(fd, raw.baseAddress!.advanced(by: offset), raw.count - offset)
                if n < 0 && errno == EINTR { continue }
                guard n > 0 else { throw OverlayWorkerFailure.unavailable }
                offset += n
            }
        }
    }

    public static func send(_ fd: Int32, data: Data, cap: Int) throws {
        guard data.count <= cap else { throw OverlayWorkerFailure.resourceExhausted }
        var header = UInt32(data.count).bigEndian
        try withUnsafeBytes(of: &header) { try writeAll(fd, Data($0)) }
        try writeAll(fd, data)
    }

    public static func receive(_ fd: Int32, cap: Int) throws -> Data {
        let header = try readExactly(fd, count: 4)
        let count = header.reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
        guard count > 0, count <= cap else { throw OverlayWorkerFailure.resourceExhausted }
        return try readExactly(fd, count: Int(count))
    }

    /// Check UID, exact process identity and signing requirement. Production cannot opt out.
    /// An explicit nil requirement is only for unsigned command-line native test executables.
    public static func authenticate(_ fd: Int32, expectedPID: pid_t, requirement: String?) throws {
        var uid: uid_t = 0
        var gid: gid_t = 0
        guard getpeereid(fd, &uid, &gid) == 0, uid == geteuid() else {
            throw OverlayWorkerFailure.permissionDenied
        }
        var pid: pid_t = 0
        var size = socklen_t(MemoryLayout<pid_t>.size)
        guard getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, &pid, &size) == 0, pid == expectedPID else {
            throw OverlayWorkerFailure.permissionDenied
        }
        if let requirement {
            var code: SecCode?
            let attrs = [kSecGuestAttributePid as String: NSNumber(value: pid)] as CFDictionary
            var req: SecRequirement?
            guard SecCodeCopyGuestWithAttributes(nil, attrs, [], &code) == errSecSuccess,
                  SecRequirementCreateWithString(requirement as CFString, [], &req) == errSecSuccess,
                  let code, let req,
                  SecCodeCheckValidity(code, [], req) == errSecSuccess else {
                throw OverlayWorkerFailure.permissionDenied
            }
        }
    }
}

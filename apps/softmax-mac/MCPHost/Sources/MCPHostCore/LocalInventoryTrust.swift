import Foundation
import MCPHostPlatform
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// The executable host accepts local servers only from administrator-installed,
/// physically canonical, non-user-writable paths. Hashes alone leave a
/// same-UID hash-to-exec replacement window. This verifier closes that window
/// against non-root writers; it does not authorize a server or grant resources.
/// Keep it separate from portable supervisor fixtures and inventory approval.
public enum LocalInventoryTrust {
    public static func validate(_ servers: [LocalServerConfiguration]) throws {
        guard !servers.isEmpty else { return }
        for server in servers {
            try validateFile(atPath: server.executable, executable: true)
            for artifact in server.artifacts { try validateFile(atPath: artifact.path) }
        }
    }

    /// Reuse the exact descriptor/ACL/boot-volume boundary for signed product
    /// resources and helper bundles. A signature does not make its path immutable.
    public static func validateDirectory(atPath path: String) throws {
        try validateResource(path, directory: true, executable: false)
    }

    public static func validateFile(atPath path: String, executable: Bool = false) throws {
        try validateResource(path, directory: false, executable: executable)
    }

    private static func validateResource(_ path: String, directory: Bool, executable: Bool) throws {
        #if os(macOS)
        guard getuid() != 0, getuid() == geteuid() else {
            throw LocalStdioError.executableUntrusted("local MCP requires an unprivileged dedicated host")
        }
        try validatePath(path, directory: directory, executable: executable)
        #else
        throw LocalStdioError.executableUntrusted("immutable local MCP resources require macOS")
        #endif
    }

    // Filesystem separators are bytes, not grapheme clusters. A combining mark
    // following "/" must never hide a kernel path component from this walk.
    static func pathComponents(_ path: String) -> [String] {
        path.utf8.split(separator: 0x2f).map { String(decoding: $0, as: UTF8.self) }
    }

    #if os(macOS)
    private static func validatePath(_ path: String, directory finalDirectory: Bool, executable: Bool) throws {
        guard path.hasPrefix("/"), path.utf8.count <= 4096, !path.utf8.contains(0),
              let resolved = realpath(path, nil) else {
            throw LocalStdioError.executableUntrusted("local MCP resource path unavailable")
        }
        defer { free(resolved) }
        // Do not retain a mutable alias and later spawn/hash through that alias.
        // Reject aliases rather than silently rewriting argv or approved pins.
        guard Array(String(cString: resolved).utf8) == Array(path.utf8) else {
            throw LocalStdioError.executableUntrusted("local MCP resource path must be physical and canonical")
        }
        let components = pathComponents(path)
        guard !components.isEmpty || finalDirectory else { throw LocalStdioError.executableUntrusted("local MCP resource must be a regular file") }
        var parent = open("/", O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW)
        guard parent >= 0 else { throw LocalStdioError.executableUntrusted("immutable root unavailable") }
        defer { close(parent) }
        try validateDescriptor(parent, directory: true, executable: false)
        guard access("/", W_OK) != 0, errno == EACCES || errno == EROFS || errno == EPERM else {
            throw LocalStdioError.executableUntrusted("local MCP root is writable or unverifiable")
        }
        for (index, name) in components.enumerated() {
            let directory = index < components.count - 1 || finalDirectory
            let flags = O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK | (directory ? O_DIRECTORY : 0)
            let next = openat(parent, name, flags)
            guard next >= 0 else { throw LocalStdioError.executableUntrusted("immutable resource component unavailable") }
            do {
                try validateDescriptor(next, directory: directory, executable: !directory && executable)
                // Mode bits do not account for ACL grants. The checked parent
                // cannot be renamed by this UID, so this lookup is bound to the
                // same immutable path component as the opened descriptor.
                guard faccessat(parent, name, W_OK, 0) != 0, errno == EACCES || errno == EROFS || errno == EPERM else {
                    throw LocalStdioError.executableUntrusted("local MCP resource is writable or unverifiable")
                }
            } catch { close(next); throw error }
            close(parent); parent = next
        }
    }

    private static func validateDescriptor(_ descriptor: Int32, directory: Bool, executable: Bool) throws {
        var info = stat()
        guard fstat(descriptor, &info) == 0, info.st_uid == 0,
              info.st_mode & 0o022 == 0,
              info.st_mode & S_IFMT == (directory ? S_IFDIR : S_IFREG),
              !executable || info.st_mode & 0o111 != 0,
              mcp_check_immutable_acl(descriptor) == 0,
              mcp_check_boot_volume(descriptor) == 0 else {
            throw LocalStdioError.executableUntrusted("local MCP resource is not administrator-controlled")
        }
    }
    #endif
}

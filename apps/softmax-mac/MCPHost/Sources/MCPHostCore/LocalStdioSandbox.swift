import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// OS-enforced containment for local MCP children. This deliberately does not
/// grant filesystem, network, Mach-service or subprocess authority from tool
/// arguments. A future reviewed resource-grant mechanism must not widen this
/// profile implicitly. Hashes are integrity checks, NOT a sandbox substitute.
///
/// sandbox-exec is deprecated but remains the system Seatbelt launcher. If it is
/// absent, rejects the profile, or the confined program cannot initialize, the
/// request fails; there is no unconfined fallback. Production inventory admission
/// remains separately fail-closed until immutable provisioning is qualified.
enum LocalStdioSandbox {
    struct Command {
        let path: String
        let arguments: [String]
    }

    static func command(for configuration: LocalServerConfiguration) throws -> Command {
        #if os(macOS)
        return try macOSCommand(for: configuration)
        #else
        throw LocalStdioError.executableUntrusted("local MCP containment requires macOS")
        #endif
    }

    /// Parameter values are argv elements, NEVER interpolated into SBPL source.
    /// In particular quotes, backslashes and newlines in a path cannot add rules.
    static func macOSCommand(for configuration: LocalServerConfiguration) throws -> Command {
        let executable = try canonicalPath(configuration.executable)
        let artifacts = try configuration.artifacts.map { try canonicalPath($0.path) }
        var definitions = ["-D", "MCP_EXECUTABLE=" + executable]
        var reads = ["(literal (param \"MCP_EXECUTABLE\"))"]
        for (index, path) in artifacts.enumerated() {
            let name = "MCP_ARTIFACT_\(index)"
            definitions += ["-D", name + "=" + path]
            reads.append("(literal (param \"\(name)\"))")
        }
        let profile = """
        (version 1)
        (deny default)
        (allow process-exec (literal (param "MCP_EXECUTABLE")))
        (allow sysctl-read)
        (allow file-read-metadata)
        (allow file-read-data
            ; libSystem initialization opens the fixed cwd "/". This permits
            ; listing that directory only, NOT reading its descendants.
            (literal "/")
            (subpath "/System/Library")
            (subpath "/usr/lib")
            (literal "/dev/null") (literal "/dev/random") (literal "/dev/urandom")
            \(reads.joined(separator: "\n    ")))
        ; file-read-data can otherwise authorize a readable dylib's mapping.
        ; Explicitly exclude every path outside the allowed runtime set rather
        ; than relying on deny-default plus a positive mapping allowlist alone.
        (deny file-map-executable
            (require-not (require-any
                (subpath "/System/Library")
                (subpath "/usr/lib")
                (literal (param "MCP_EXECUTABLE")))))
        (allow file-map-executable
            (subpath "/System/Library")
            (subpath "/usr/lib")
            (literal (param "MCP_EXECUTABLE")))
        """
        return Command(path: "/usr/bin/sandbox-exec",
                       arguments: definitions + ["-p", profile, executable] + configuration.arguments)
    }

    private static func canonicalPath(_ path: String) throws -> String {
        guard path.hasPrefix("/"), !path.utf8.contains(0), path.utf8.count <= 4096 else {
            throw LocalStdioError.invalidConfiguration("invalid sandbox resource path")
        }
        // Foundation's resolvingSymlinksInPath may retain macOS's /var alias.
        // Seatbelt matches the physical /private/var vnode path. realpath is also
        // fail-closed on missing components rather than authorizing a future file.
        guard let resolved = realpath(path, nil) else {
            throw LocalStdioError.executableUnavailable("sandbox resource unavailable")
        }
        defer { free(resolved) }
        return String(cString: resolved)
    }
}

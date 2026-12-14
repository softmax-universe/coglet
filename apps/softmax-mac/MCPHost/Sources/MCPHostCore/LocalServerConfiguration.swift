import Foundation
import MCPHostPlatform
#if canImport(Darwin)
import Darwin
#elseif canImport(Glibc)
import Glibc
#elseif canImport(Musl)
import Musl
#endif
#if canImport(CryptoKit)
import CryptoKit
#elseif canImport(Crypto)
import Crypto
#endif

// MARK: - Public configuration

/// One allowlisted local stdio MCP server. Trust in this value (that it came
/// from the user's Settings allowlist) is established by the caller.
public struct LocalServerConfiguration: Codable, Sendable, Equatable {
    /// Stable server id, `[A-Za-z0-9._-]{1,64}`.
    public var id: String
    /// Absolute path of the executable. Symlinks are followed for hashing.
    public var executable: String
    /// Explicit argv[1...] (argv[0] is `executable`).
    public var arguments: [String]
    /// Lowercase/uppercase hex SHA-256 of the executable file bytes.
    public var executableSHA256: String
    /// The ONLY environment variables the child receives. Nothing is inherited.
    public var environment: [String: String]
    /// Files the executable loads that are NOT the executable itself (an
    /// interpreter's script, a launcher's payload). Each is pinned by absolute
    /// path + SHA-256, verified at spawn, and watched for replacement while the
    /// child is reused. Omitted from the canonical JSON when empty.
    public var artifacts: [LocalArtifactPin]

    public init(
        id: String,
        executable: String,
        arguments: [String] = [],
        executableSHA256: String,
        environment: [String: String] = [:],
        artifacts: [LocalArtifactPin] = []
    ) {
        self.id = id
        self.executable = executable
        self.arguments = arguments
        self.executableSHA256 = executableSHA256
        self.environment = environment
        self.artifacts = artifacts
    }

    private enum CodingKeys: String, CodingKey { case id, executable, arguments, executableSHA256, environment, artifacts }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        executable = try c.decode(String.self, forKey: .executable)
        arguments = try c.decode([String].self, forKey: .arguments)
        executableSHA256 = try c.decode(String.self, forKey: .executableSHA256)
        environment = try c.decode([String: String].self, forKey: .environment)
        artifacts = try c.decodeIfPresent([LocalArtifactPin].self, forKey: .artifacts) ?? []
    }
    public func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(executable, forKey: .executable)
        try c.encode(arguments, forKey: .arguments)
        try c.encode(executableSHA256, forKey: .executableSHA256)
        try c.encode(environment, forKey: .environment)
        if !artifacts.isEmpty { try c.encode(artifacts, forKey: .artifacts) }
    }

    /// Config fingerprint: `SHA256( canonicalJSON(config, sortedKeys) || 0x00 || lowercase-hex SHA256(executable bytes) )`
    /// as lowercase hex (binds the actual executable bytes, read from disk now). Reads and hashes the executable on disk. Throws if the
    /// configuration is invalid or the executable is missing/untrusted. Does NOT
    /// compare against `executableSHA256`; spawning does that.
    public func fingerprint() throws -> String {
        let normalized = try LocalStdioValidation.normalized(self)
        let canonical = try LocalStdioValidation.canonicalJSON(normalized)
        // Artifact bytes (read from disk now) are bound after the canonical config.
        var prefix = canonical
        for artifact in normalized.artifacts {
            let info = try LocalStdioExecutable.hash(path: artifact.path, prefix: Data(), requireExecutable: false, requireTrusted: true)
            prefix.append(0); prefix.append(Data(info.executableHex.utf8))
        }
        return try LocalStdioExecutable.hash(path: normalized.executable, prefix: prefix).fingerprintHex
    }
}

/// A non-executable file the pinned executable depends on.
public struct LocalArtifactPin: Codable, Sendable, Equatable {
    public var path: String
    public var sha256: String
    public init(path: String, sha256: String) { self.path = path; self.sha256 = sha256 }
}

// MARK: - Public hashing helpers

public enum LocalStdioHash {
    public static func sha256Hex(_ data: Data) -> String {
        var h = LocalSHA256()
        data.withUnsafeBytes { h.update($0) }
        return h.finalizeHex()
    }

    /// Streams the file at `path` (symlinks followed).
    public static func sha256Hex(ofFileAt path: String) throws -> String {
        try LocalStdioExecutable.hash(path: path, prefix: Data(), requireExecutable: false).executableHex
    }
}

// MARK: - Errors

public enum LocalStdioError: Error, Sendable, Equatable, CustomStringConvertible {
    case invalidConfiguration(String)
    case invalidRequest(String)
    case executableUnavailable(String)
    case executableUntrusted(String)
    case executableHashMismatch
    case executableChanged
    case artifactHashMismatch
    case spawnFailed(errno: Int32)
    case timeout
    case serverExited
    case frameTooLarge(limit: Int)
    case protocolViolation(String)
    case unsupportedProtocolVersion
    /// JSON-RPC error object returned by the server. `message` is truncated
    /// and passed through the supervisor's scrub closure.
    case rpcError(code: Int, message: String)
    case stopped
    case ioFailure(String)

    /// Stable machine-readable code.
    public var code: String {
        switch self {
        case .invalidConfiguration: return "invalid_configuration"
        case .invalidRequest: return "invalid_request"
        case .executableUnavailable: return "executable_unavailable"
        case .executableUntrusted: return "executable_untrusted"
        case .executableHashMismatch: return "executable_hash_mismatch"
        case .executableChanged: return "executable_changed"
        case .artifactHashMismatch: return "artifact_hash_mismatch"
        case .spawnFailed: return "spawn_failed"
        case .timeout: return "timeout"
        case .serverExited: return "server_exited"
        case .frameTooLarge: return "frame_too_large"
        case .protocolViolation: return "protocol_violation"
        case .unsupportedProtocolVersion: return "unsupported_protocol_version"
        case .rpcError: return "rpc_error"
        case .stopped: return "stopped"
        case .ioFailure: return "io_failure"
        }
    }

    public var description: String {
        switch self {
        case .invalidConfiguration(let m): return "\(code): \(m)"
        case .invalidRequest(let m): return "\(code): \(m)"
        case .executableUnavailable(let m): return "\(code): \(m)"
        case .executableUntrusted(let m): return "\(code): \(m)"
        case .spawnFailed(let e): return "\(code): errno \(e)"
        case .frameTooLarge(let l): return "\(code): limit \(l)"
        case .protocolViolation(let m): return "\(code): \(m)"
        case .rpcError(let c, let m): return "\(code): \(c) \(m)"
        case .ioFailure(let m): return "\(code): \(m)"
        default: return code
        }
    }
}

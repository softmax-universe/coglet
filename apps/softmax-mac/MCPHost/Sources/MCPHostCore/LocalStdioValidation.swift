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

// MARK: - Request preparation / validation

struct Prepared {
    let config: LocalServerConfiguration
    let canonicalJSON: Data
    let configDigest: String
    let method: String
    let params: [UInt8]?

    init(configuration: LocalServerConfiguration, method: String, params: Data, maxFrameBytes: Int) throws {
        guard LocalStdioSupervisor.allowedCallerMethods.contains(method) else {
            throw LocalStdioError.invalidRequest("method not allowed")
        }
        config = try LocalStdioValidation.normalized(configuration)
        canonicalJSON = try LocalStdioValidation.canonicalJSON(config)
        configDigest = LocalStdioHash.sha256Hex(canonicalJSON)
        self.method = method
        if params.isEmpty {
            self.params = nil
        } else {
            guard params.count <= maxFrameBytes else { throw LocalStdioError.invalidRequest("params exceed frame limit") }
            guard (try? JSONSerialization.jsonObject(with: params, options: [])) is [String: Any] else {
                throw LocalStdioError.invalidRequest("params must be a JSON object")
            }
            self.params = LocalStdioJSON.minify(Array(params))
        }
    }
}

enum LocalStdioValidation {
    static func normalized(_ c: LocalServerConfiguration) throws -> LocalServerConfiguration {
        var out = c
        let idOK = (1...64).contains(c.id.utf8.count) && c.id.utf8.allSatisfy {
            ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x41 && $0 <= 0x5A) || ($0 >= 0x61 && $0 <= 0x7A) || $0 == 0x2E || $0 == 0x5F || $0 == 0x2D
        }
        guard idOK else { throw LocalStdioError.invalidConfiguration("id") }

        guard c.executable.hasPrefix("/"), c.executable.utf8.count <= 4096, !c.executable.utf8.contains(0),
              !c.executable.split(separator: "/", omittingEmptySubsequences: true).contains("..") else {
            throw LocalStdioError.invalidConfiguration("executable must be an absolute path without '..'")
        }

        guard c.arguments.count <= 256,
              c.arguments.reduce(0, { $0 + $1.utf8.count + 1 }) <= 128 * 1024,
              !c.arguments.contains(where: { $0.utf8.contains(0) }) else {
            throw LocalStdioError.invalidConfiguration("arguments")
        }

        let hash = c.executableSHA256.lowercased()
        guard hash.utf8.count == 64, hash.utf8.allSatisfy({ ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x61 && $0 <= 0x66) }) else {
            throw LocalStdioError.invalidConfiguration("executableSHA256")
        }
        out.executableSHA256 = hash

        guard c.artifacts.count <= 64 else { throw LocalStdioError.invalidConfiguration("artifacts") }
        var seen = Set<String>()
        out.artifacts = try c.artifacts.map { a in
            guard a.path.hasPrefix("/"), a.path.utf8.count <= 4096, !a.path.utf8.contains(0),
                  !a.path.split(separator: "/", omittingEmptySubsequences: true).contains(".."),
                  seen.insert(a.path).inserted else { throw LocalStdioError.invalidConfiguration("artifact path") }
            let h = a.sha256.lowercased()
            guard h.utf8.count == 64, h.utf8.allSatisfy({ ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x61 && $0 <= 0x66) }) else {
                throw LocalStdioError.invalidConfiguration("artifact sha256")
            }
            return LocalArtifactPin(path: a.path, sha256: h)
        }

        guard c.environment.count <= 256 else { throw LocalStdioError.invalidConfiguration("environment") }
        var envBytes = 0
        for (k, v) in c.environment {
            let kb = Array(k.utf8)
            guard let first = kb.first, first == 0x5F || (first >= 0x41 && first <= 0x5A) || (first >= 0x61 && first <= 0x7A),
                  kb.count <= 256,
                  kb.allSatisfy({ ($0 >= 0x30 && $0 <= 0x39) || ($0 >= 0x41 && $0 <= 0x5A) || ($0 >= 0x61 && $0 <= 0x7A) || $0 == 0x5F }) else {
                throw LocalStdioError.invalidConfiguration("environment key")
            }
            // Loader-injection variables would bypass the executable hash pin.
            let upper = k.uppercased()
            guard !upper.hasPrefix("DYLD_"), !upper.hasPrefix("LD_") else {
                throw LocalStdioError.invalidConfiguration("environment key not allowed")
            }
            guard !v.utf8.contains(0) else { throw LocalStdioError.invalidConfiguration("environment value") }
            envBytes += kb.count + v.utf8.count + 2
        }
        guard envBytes <= 256 * 1024 else { throw LocalStdioError.invalidConfiguration("environment too large") }
        return out
    }

    static func canonicalJSON(_ c: LocalServerConfiguration) throws -> Data {
        let enc = JSONEncoder()
        enc.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        do { return try enc.encode(c) } catch { throw LocalStdioError.invalidConfiguration("encode") }
    }
}

// MARK: - Executable hashing / identity

struct LocalStdioExecutableInfo {
    var executableHex: String
    var fingerprintHex: String
    var identity: LocalStdioFileIdentity
}

struct LocalStdioFileIdentity: Equatable {
    var dev: UInt64
    var ino: UInt64
    var size: Int64
    var mtimeSec: Int64
    var mtimeNsec: Int64

    init(_ st: stat) {
        dev = UInt64(truncatingIfNeeded: st.st_dev)
        ino = UInt64(truncatingIfNeeded: st.st_ino)
        size = Int64(st.st_size)
        #if canImport(Darwin)
        mtimeSec = Int64(st.st_mtimespec.tv_sec)
        mtimeNsec = Int64(st.st_mtimespec.tv_nsec)
        #else
        mtimeSec = Int64(st.st_mtim.tv_sec)
        mtimeNsec = Int64(st.st_mtim.tv_nsec)
        #endif
    }
}

enum LocalStdioExecutable {
    static func identity(path: String) throws -> LocalStdioFileIdentity {
        var st = stat()
        guard stat(path, &st) == 0 else { throw LocalStdioError.executableUnavailable("stat errno \(errno)") }
        return LocalStdioFileIdentity(st)
    }

    struct Pins {
        var exe: LocalStdioExecutableInfo
        /// (path, identity) of the executable and every artifact, for change detection.
        var watched: [(path: String, identity: LocalStdioFileIdentity)]
    }

    /// Hashes the executable and every artifact and compares against the pins.
    static func verifyPins(_ config: LocalServerConfiguration, prefix: Data) throws -> Pins {
        var prefix = prefix
        var watched: [(path: String, identity: LocalStdioFileIdentity)] = []
        var artifactInfos: [LocalStdioExecutableInfo] = []
        for artifact in config.artifacts {
            let info = try hash(path: artifact.path, prefix: Data(), requireExecutable: false, requireTrusted: true)
            guard info.executableHex == artifact.sha256 else { throw LocalStdioError.artifactHashMismatch }
            artifactInfos.append(info)
            watched.append((artifact.path, info.identity))
            prefix.append(0); prefix.append(Data(info.executableHex.utf8))
        }
        let exe = try hash(path: config.executable, prefix: prefix)
        guard exe.executableHex == config.executableSHA256 else { throw LocalStdioError.executableHashMismatch }
        // Narrow the hash->exec window: the file we hashed must still be the file at the path.
        guard try identity(path: config.executable) == exe.identity else { throw LocalStdioError.executableChanged }
        for (i, artifact) in config.artifacts.enumerated() where try identity(path: artifact.path) != artifactInfos[i].identity {
            throw LocalStdioError.executableChanged
        }
        watched.insert((config.executable, exe.identity), at: 0)
        return Pins(exe: exe, watched: watched)
    }

    /// Streams the file once, producing the plain SHA-256 of its bytes and the
    /// config fingerprint `SHA256(prefix || 0x00 || lowercase-hex(SHA256(bytes)))`.
    static func hash(path: String, prefix: Data, requireExecutable: Bool = true, requireTrusted: Bool? = nil) throws -> LocalStdioExecutableInfo {
        let fd = open(path, O_RDONLY | O_CLOEXEC)
        guard fd >= 0 else { throw LocalStdioError.executableUnavailable("open errno \(errno)") }
        defer { close(fd) }
        var st = stat()
        guard fstat(fd, &st) == 0 else { throw LocalStdioError.executableUnavailable("fstat errno \(errno)") }
        let mode = UInt32(st.st_mode)
        guard mode & 0o170000 == 0o100000 else { throw LocalStdioError.executableUnavailable("not a regular file") }
        if requireExecutable {
            guard mode & 0o111 != 0 else { throw LocalStdioError.executableUnavailable("not executable") }
        }
        if requireTrusted ?? requireExecutable {
            guard mode & 0o022 == 0 else { throw LocalStdioError.executableUntrusted("writable by group or others") }
            guard st.st_uid == 0 || st.st_uid == geteuid() else { throw LocalStdioError.executableUntrusted("unexpected owner") }
        }
        var plain = LocalSHA256()
        var buffer = [UInt8](repeating: 0, count: 1 << 20)
        while true {
            let n = buffer.withUnsafeMutableBytes { read(fd, $0.baseAddress, $0.count) }
            if n == 0 { break }
            if n < 0 {
                if errno == EINTR { continue }
                throw LocalStdioError.executableUnavailable("read errno \(errno)")
            }
            buffer.withUnsafeBytes { plain.update(UnsafeRawBufferPointer(rebasing: $0[0..<n])) }
        }
        let executableHex = plain.finalizeHex()
        var fp = LocalSHA256()
        prefix.withUnsafeBytes { fp.update($0) }
        [UInt8(0)].withUnsafeBytes { fp.update($0) }
        Array(executableHex.utf8).withUnsafeBytes { fp.update($0) }
        return LocalStdioExecutableInfo(
            executableHex: executableHex, fingerprintHex: fp.finalizeHex(),
            identity: LocalStdioFileIdentity(st))
    }
}

// Local stdio MCP supervisor for SoftmaxMCPHost.
//
// Spawns user-allowlisted local MCP servers on demand over direct stdio pipes
// (no TCP, no shell), pins them by absolute executable path + explicit argv +
// SHA-256 of the executable bytes, runs them with an explicit-only environment
// in their own process group, enforces per-call deadlines and bounded stdout
// frames, reaps idle servers, and kills whole process groups (including
// grandchildren that stayed in the group) on stop / config change / deinit.
//
// Cancellation: callers pass an `MCPCancellationToken`. The child is published to
// its slot (and registered with the token) in the same critical section as
// `posix_spawn`, BEFORE the handshake, so stop / revocation can kill it at any
// point and no spawn or request write is admitted after revocation. `stop` only
// signals process groups; reaping happens off the caller's thread.
//
// Independent of parent policy types: the only host hook is the `scrub`
// closure applied to any server-originated text before it is placed in an
// error value. Server stderr is never captured or emitted (it is wired to
// /dev/null, which is the drain).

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

// MARK: - Supervisor

public final class LocalStdioSupervisor: @unchecked Sendable {
    /// MCP revisions this client can speak (all newline-delimited stdio).
    static let supportedProtocolVersions: [String] = ["2025-06-18", "2025-03-26", "2024-11-05"]
    static let allowedCallerMethods: Set<String> = ["tools/list", "tools/call"]
    static let maxTimeout: TimeInterval = 3600

    private let idleNanos: UInt64
    private let maxFrameBytes: Int
    private let scrub: @Sendable (String) -> String
    private let unconfinedForTesting: Bool
    private let writeSizeForTesting: (@Sendable (Int, Int) -> Int)?

    private let tableLock = NSLock()
    private var table: [String: Slot] = [:]
    private var shuttingDown = false // guarded by tableLock
    private let shutdownLock = NSLock()
    private var timer: DispatchSourceTimer?
    private let reapQueue: DispatchQueue
    private let retiredReaps = DispatchGroup()

    /// - Parameters:
    ///   - idleSeconds: idle expiry for a running child (default 300 s). A
    ///     background timer calls `reapIdle()`; callers may also call it.
    ///   - maxFrameBytes: maximum bytes of one stdout JSON-RPC line (and of one
    ///     outgoing request line). Exceeding it kills the child.
    ///   - scrub: applied to every server-originated string that ends up in a
    ///     thrown error (JSON-RPC error messages). Pass the host's lease scrubber.
    public convenience init(
        idleSeconds: TimeInterval = 300,
        maxFrameBytes: Int = 4 * 1024 * 1024,
        scrub: @escaping @Sendable (String) -> String = { $0 }
    ) {
        self.init(idleSeconds: idleSeconds, maxFrameBytes: maxFrameBytes, scrub: scrub,
                  unconfinedForTesting: false)
    }

    /// Internal fixture seam only. The executable target cannot select this
    /// initializer, and no decoded configuration can turn containment off.
    init(
        idleSeconds: TimeInterval = 300,
        maxFrameBytes: Int = 4 * 1024 * 1024,
        scrub: @escaping @Sendable (String) -> String = { $0 },
        unconfinedForTesting: Bool,
        reapQueue: DispatchQueue = DispatchQueue(label: "softmax.mcphost.localstdio.stop", qos: .utility),
        writeSizeForTesting: (@Sendable (Int, Int) -> Int)? = nil
    ) {
        self.unconfinedForTesting = unconfinedForTesting
        self.reapQueue = reapQueue
        self.writeSizeForTesting = writeSizeForTesting
        let idle = idleSeconds.isFinite ? max(0, idleSeconds) : 300
        self.idleNanos = UInt64(min(idle, 86_400 * 30) * 1_000_000_000)
        self.maxFrameBytes = max(1024, maxFrameBytes)
        self.scrub = scrub

        let interval = max(0.05, min(idle / 2, 30))
        let t = DispatchSource.makeTimerSource(queue: DispatchQueue(label: "softmax.mcphost.localstdio.reaper", qos: .utility))
        t.schedule(deadline: .now() + interval, repeating: interval)
        t.setEventHandler { [weak self] in self?.reapIdle() }
        t.resume()
        self.timer = t
    }

    deinit {
        timer?.cancel()
        stopAll()
    }

    /// Sends one JSON-RPC request to the server described by `configuration`
    /// (spawning and initializing it first if needed) and returns the raw bytes
    /// of the JSON-RPC `result` member, byte-for-byte as the server sent it.
    ///
    /// - `method` must be `tools/list` or `tools/call`.
    /// - `params` is a JSON object (or empty `Data` for no params).
    /// - `timeout` bounds spawn + handshake + request together. On timeout,
    ///   malformed/oversized frames, or server exit the child process group is
    ///   killed and the next call respawns. JSON-RPC errors from the server throw
    ///   `.rpcError` and keep the child.
    /// Blocking; call from a worker queue. Calls for one server id serialize;
    /// different ids run concurrently.
    public func request(
        configuration: LocalServerConfiguration,
        method: String,
        params: Data,
        timeout: TimeInterval,
        token: MCPCancellationToken = .unrevocable,
        terminateAfter: Bool = false
    ) throws -> Data {
        try request(configuration: configuration, method: method, params: params, timeout: timeout,
                    token: token, terminateAfter: terminateAfter, verify: nil)
    }

    /// Verify on the selected process under the same I/O lock and deadline as the call.
    func request(
        configuration: LocalServerConfiguration,
        method: String,
        params: Data,
        timeout: TimeInterval,
        token: MCPCancellationToken,
        terminateAfter: Bool,
        verify: ((Data) throws -> Void)?
    ) throws -> Data {
        guard timeout.isFinite, timeout > 0, timeout <= Self.maxTimeout else {
            throw LocalStdioError.invalidRequest("timeout out of range")
        }
        let deadline = Deadline(seconds: timeout)
        let prepared = try Prepared(configuration: configuration, method: method, params: params, maxFrameBytes: maxFrameBytes)
        try checkCancellation(token)

        let slot = try lockedSlot(for: prepared.config.id, deadline: deadline, token: token)
        defer { slot.io.unlock() }
        // Runs before the unlock above: a one-shot (secret-bearing) child dies inside
        // this slot's critical section, never touching a successor's child.
        defer { if terminateAfter { terminate(slot) } }
        try checkCancellation(token) // stop may have landed while queued behind another request
        let epoch = slot.stopEpoch

        // Fingerprint (config) change, on-disk executable change, or a dead child:
        // terminate the previous instance before anything else.
        if let current = slot.process {
            if current.killRequested || current.configDigest != prepared.configDigest || current.watchedFilesChanged() || !current.isRunning() {
                terminate(slot)
            }
        }
        var guardRegistration: MCPCancellationToken.Registration?
        defer { guardRegistration?.release() }
        let process: ServerProcess
        if let existing = slot.process {
            // A reused child is guarded by this request's token too.
            do { guardRegistration = try token.register { [existing] in existing.killGroup() } }
            catch let failure as MCPFailure where failure.code == "cancelled" { throw LocalStdioError.stopped }
            process = existing
        } else {
            let (spawned, registration) = try spawnAndInitialize(prepared, deadline: deadline, token: token, slot: slot, epoch: epoch)
            guardRegistration = registration
            process = spawned
            slot.lastUsed = monotonicNanos()
        }
        func exchangeOnProcess(method: String, params: [UInt8]?) throws -> Data {
            do {
                let result = try exchange(process, method: method, params: params, deadline: deadline, token: token)
                slot.lastUsed = monotonicNanos()
                return result
            } catch {
                if let local = error as? LocalStdioError, case .rpcError = local {
                    slot.lastUsed = monotonicNanos()
                    throw error
                }
                // A failed exchange can leave a partial frame in the pipes.
                // We still own slot.io, so no successor can have been published.
                terminate(slot)
                throw error
            }
        }
        if let verify {
            let tools = try exchangeOnProcess(method: "tools/list", params: Array("{}".utf8))
            try verify(tools)
        }
        return try exchangeOnProcess(method: prepared.method, params: prepared.params)
    }

    private func checkCancellation(_ token: MCPCancellationToken) throws {
        do { try token.check() }
        catch let failure as MCPFailure where failure.code == "cancelled" { throw LocalStdioError.stopped }
    }

    /// Terminates children idle for at least `idleSeconds` (and any that already
    /// died). Never blocks on a busy server.
    public func reapIdle() {
        let now = monotonicNanos()
        let slots = tableLock.withLock { Array(table) }
        for (id, slot) in slots {
            guard slot.io.try() else { continue }
            defer { slot.io.unlock() }
            if let p = slot.process, !p.isRunning() || now &- slot.lastUsed >= idleNanos {
                terminate(slot)
            }
            if slot.process == nil {
                slot.retired = true
                tableLock.withLock { if table[id] === slot { table[id] = nil } }
            }
        }
    }

    /// Kills every child process group now (in-flight requests fail with
    /// `.stopped`), closes admission permanently, and waits until all children
    /// are reaped. Shutdown path only;
    /// request-path cancellation uses tokens and `stop(serverID:)`.
    public func stopAll() {
        shutdownLock.lock(); defer { shutdownLock.unlock() }
        let victims = tableLock.withLock {
            shuttingDown = true
            return table.values.map { ($0, $0.cancelCurrent(closing: true)) }
        }
        for (slot, victim) in victims {
            slot.io.lock()
            victim?.finalize()
            terminate(slot)
            slot.io.unlock()
        }
        // stop(serverID:) registers retired victims under tableLock before this
        // shutdown can take its snapshot. No new retirements can queue after it.
        retiredReaps.wait()
    }

    /// Kills one server's process group (e.g. when the user removes it from the
    /// allowlist). Bounded: signals the group, invalidates any spawn that has not
    /// published yet, and returns; reaping happens on a background queue. Works
    /// during spawn/handshake because the child is published before the handshake.
    public func stop(serverID: String) {
        tableLock.withLock {
            guard !shuttingDown, let slot = table[serverID], let victim = slot.cancelCurrent() else { return }
            reapQueue.async(group: retiredReaps) {
                slot.io.withLock { victim.finalize() }
            }
        }
    }

    /// Ids of servers that currently have a live child.
    public var runningServerIDs: [String] {
        let slots = tableLock.withLock { Array(table) }
        return slots.compactMap { id, slot in (slot.process?.isRunning() ?? false) ? id : nil }.sorted()
    }

    // MARK: Slots

    private final class Slot: @unchecked Sendable {
        let io = NSLock()                 // serializes spawn/exchange/finalize for one id
        private let stateLock = NSLock()  // guards `_process` and `_stopEpoch` for cross-thread kill
        private var _process: ServerProcess?
        private var _stopEpoch: UInt64 = 0
        private var closed = false
        var retired = false               // guarded by io
        var lastUsed: UInt64 = 0          // guarded by io
        var process: ServerProcess? {
            get { stateLock.withLock { _process } }
            set { stateLock.withLock { _process = newValue } }
        }
        var stopEpoch: UInt64 { stateLock.withLock { _stopEpoch } }
        /// Non-blocking: bump the epoch (so a spawn that has not published yet is
        /// refused) and SIGKILL whatever is published. Returns the victim.
        func cancelCurrent(closing: Bool = false) -> ServerProcess? {
            stateLock.withLock {
                _stopEpoch &+= 1
                if closing { closed = true }
                let victim = _process
                victim?.killGroup()
                _process = nil
                return victim
            }
        }
        /// Spawn + publish under the state lock, refused if a stop landed since `epoch`.
        func publish(epoch: UInt64, _ make: () throws -> ServerProcess) throws -> ServerProcess {
            try stateLock.withLock {
                guard !closed, _stopEpoch == epoch else { throw LocalStdioError.stopped }
                let p = try make()
                _process = p
                return p
            }
        }
        /// Caller holds `io`.
        func terminate() {
            if let p = process { p.finalize(); process = nil }
        }
    }

    private func lockedSlot(for id: String, deadline: Deadline, token: MCPCancellationToken) throws -> Slot {
        while true {
            try checkCancellation(token)
            guard deadline.remainingMilliseconds() != nil else { throw LocalStdioError.timeout }
            let slot = try tableLock.withLock { () throws -> Slot in
                guard !shuttingDown else { throw LocalStdioError.stopped }
                if let s = table[id] { return s }
                let s = Slot()
                table[id] = s
                return s
            }
            guard slot.io.try() else { usleep(1000); continue }
            if !slot.retired { return slot }
            slot.io.unlock()
        }
    }

    /// Caller holds `slot.io`.
    private func terminate(_ slot: Slot) { slot.terminate() }

    // MARK: Spawn + handshake

    private func spawnAndInitialize(
        _ prepared: Prepared, deadline: Deadline, token: MCPCancellationToken, slot: Slot, epoch: UInt64
    ) throws -> (ServerProcess, MCPCancellationToken.Registration) {
        let config = prepared.config
        let pins = try LocalStdioExecutable.verifyPins(config, prefix: prepared.canonicalJSON)
        let command = unconfinedForTesting
            ? LocalStdioSandbox.Command(path: config.executable, arguments: config.arguments)
            : try LocalStdioSandbox.command(for: config)
        guard deadline.remainingMilliseconds() != nil else { throw LocalStdioError.timeout }
        // The effect: spawn + publish to the slot + register the kill hook happen in
        // ONE critical section with `revoke()` (token) and `stop(serverID:)` (slot).
        let admitted: (value: ServerProcess, registration: MCPCancellationToken.Registration)
        do {
            admitted = try token.admit {
                let process = try slot.publish(epoch: epoch) {
                    let spawned = try LocalStdioSpawn.spawn(path: command.path, arguments: command.arguments, environment: config.environment)
                    return ServerProcess(
                        pid: spawned.pid, stdinFD: spawned.stdinFD, stdoutFD: spawned.stdoutFD,
                        executablePath: config.executable, identity: pins.exe.identity, watched: pins.watched,
                        configDigest: prepared.configDigest, fingerprint: pins.exe.fingerprintHex)
                }
                return (process, { [process] in process.killGroup() })
            }
        } catch let failure as MCPFailure where failure.code == "cancelled" {
            throw LocalStdioError.stopped
        }
        let process = admitted.value
        do {
            // The pinned files must still be what we hashed. A swap in the
            // hash->exec window is detected before ANY request byte is sent.
            if process.watchedFilesChanged() { throw LocalStdioError.executableChanged }
            try handshake(process, deadline: deadline, token: token)
            return (process, admitted.registration)
        } catch {
            admitted.registration.release()
            terminate(slot)
            throw error
        }
    }

    private func handshake(_ p: ServerProcess, deadline: Deadline, token: MCPCancellationToken) throws {
        let initParams = Array(#"{"protocolVersion":"\#(Self.supportedProtocolVersions[0])","capabilities":{},"clientInfo":{"name":"SoftmaxMCPHost","version":"1"}}"#.utf8)
        let result = try exchange(p, method: "initialize", params: initParams, deadline: deadline, token: token)
        guard let obj = try? JSONSerialization.jsonObject(with: result, options: []) as? [String: Any],
              let version = obj["protocolVersion"] as? String else {
            throw LocalStdioError.protocolViolation("initialize result malformed")
        }
        guard Self.supportedProtocolVersions.contains(version) else { throw LocalStdioError.unsupportedProtocolVersion }
        try writeAll(p, Array(#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.utf8) + [0x0A], deadline: deadline, token: token)
    }

    // MARK: Request/response

    private func exchange(_ p: ServerProcess, method: String, params: [UInt8]?, deadline: Deadline, token: MCPCancellationToken) throws -> Data {
        p.nextID += 1
        let id = p.nextID
        var line = Array(#"{"jsonrpc":"2.0","id":"#.utf8)
        line += Array(String(id).utf8)
        line += Array(#","method":""#.utf8)
        line += Array(method.utf8)
        line += [0x22]
        if let params {
            line += Array(#","params":"#.utf8)
            line += params
        }
        line += [0x7D, 0x0A]
        guard line.count <= maxFrameBytes + 1 else { throw LocalStdioError.invalidRequest("request exceeds frame limit") }
        try writeAll(p, line, deadline: deadline, token: token)

        while true {
            let frame = try readFrame(p, deadline: deadline, token: token)
            guard (try? JSONSerialization.jsonObject(with: Data(frame), options: [])) is [String: Any],
                  let members = LocalStdioJSON.topLevelMembers(frame) else {
                throw LocalStdioError.protocolViolation("invalid JSON-RPC frame")
            }
            if members["method"] != nil {
                // Server-initiated request or notification.
                if let idRange = members["id"], let first = frame[idRange].first,
                   first == 0x22 || first == 0x2D || (0x30...0x39).contains(first) {
                    let rawID = Array(frame[idRange])
                    var reply = Array(#"{"jsonrpc":"2.0","id":"#.utf8) + rawID
                    let isPing = members["method"].flatMap { String(decoding: frame[$0], as: UTF8.self) } == "\"ping\""
                    reply += Array((isPing
                        ? #","result":{}}"#
                        : #","error":{"code":-32601,"message":"Method not found"}}"#).utf8)
                    reply.append(0x0A)
                    try writeAll(p, reply, deadline: deadline, token: token)
                }
                continue
            }
            guard let idRange = members["id"] else { throw LocalStdioError.protocolViolation("frame without id or method") }
            let idText = String(decoding: frame[idRange], as: UTF8.self)
            if let errRange = members["error"] {
                if idText != "null", Int(idText) != id { continue }
                throw rpcError(from: Data(frame[errRange]))
            }
            guard Int(idText) == id else { continue } // stale/unknown id: ignore
            guard let resultRange = members["result"] else { throw LocalStdioError.protocolViolation("response without result") }
            return Data(frame[resultRange])
        }
    }

    private func rpcError(from raw: Data) -> LocalStdioError {
        guard let obj = (try? JSONSerialization.jsonObject(with: raw, options: [])) as? [String: Any] else {
            return .protocolViolation("malformed error object")
        }
        let code = (obj["code"] as? NSNumber)?.intValue ?? -32603
        var message = (obj["message"] as? String) ?? ""
        if message.count > 512 { message = String(message.prefix(512)) }
        return .rpcError(code: code, message: scrub(message))
    }

    private func readFrame(_ p: ServerProcess, deadline: Deadline, token: MCPCancellationToken) throws -> [UInt8] {
        while true {
            if let nl = p.readBuffer[p.scanFrom...].firstIndex(of: 0x0A) {
                var line = Array(p.readBuffer[0..<nl])
                p.readBuffer.removeSubrange(0...nl)
                p.scanFrom = 0
                if line.last == 0x0D { line.removeLast() }
                if line.count > maxFrameBytes { throw LocalStdioError.frameTooLarge(limit: maxFrameBytes) }
                if line.allSatisfy(LocalStdioJSON.isWhitespace) { continue }
                return line
            }
            p.scanFrom = p.readBuffer.count
            if p.readBuffer.count > maxFrameBytes { throw LocalStdioError.frameTooLarge(limit: maxFrameBytes) }
            try wait(p, fd: p.stdoutFD, events: Int16(POLLIN), deadline: deadline, token: token)
            let n = p.chunk.withUnsafeMutableBytes { read(p.stdoutFD, $0.baseAddress, $0.count) }
            if n > 0 {
                p.readBuffer.append(contentsOf: p.chunk[0..<n])
            } else if n == 0 {
                throw p.killRequested ? LocalStdioError.stopped : LocalStdioError.serverExited
            } else if errno != EAGAIN && errno != EINTR && errno != EWOULDBLOCK {
                throw p.killRequested ? LocalStdioError.stopped : LocalStdioError.ioFailure("read errno \(errno)")
            }
        }
    }

    private func writeAll(_ p: ServerProcess, _ bytes: [UInt8], deadline: Deadline, token: MCPCancellationToken) throws {
        var offset = 0
        while offset < bytes.count {
            try wait(p, fd: p.stdinFD, events: Int16(POLLOUT), deadline: deadline, token: token)
            let remaining = bytes.count - offset
            // The internal fixture can force a short write and drive its clock
            // after poll reports writable, before the token admits the syscall.
            let count = min(remaining, max(1, writeSizeForTesting?(offset, remaining) ?? remaining))
            // The write itself is admitted under the process lock that `killGroup()` also
            // takes: either it precedes the kill, or it is refused. Never after.
            let (n, err) = try p.admittedWrite(bytes, from: offset, count: count, deadline: deadline, token: token)
            if n > 0 {
                offset += n
            } else if n < 0 && err != EAGAIN && err != EINTR && err != EWOULDBLOCK {
                if p.killRequested { throw LocalStdioError.stopped }
                throw err == EPIPE ? LocalStdioError.serverExited : LocalStdioError.ioFailure("write errno \(err)")
            }
        }
    }

    /// Waits for fd readiness within the deadline, waking at least every 100 ms
    /// to notice `killGroup()`.
    private func wait(_ p: ServerProcess, fd: Int32, events: Int16, deadline: Deadline, token: MCPCancellationToken) throws {
        while true {
            if p.killRequested { throw LocalStdioError.stopped }
            try checkCancellation(token)
            guard let ms = deadline.remainingMilliseconds() else { throw LocalStdioError.timeout }
            var pfd = pollfd(fd: fd, events: events, revents: 0)
            let r = poll(&pfd, 1, min(ms, 100))
            if r > 0 { return }
            if r < 0 && errno != EINTR { throw LocalStdioError.ioFailure("poll errno \(errno)") }
        }
    }
}

// MARK: - Request preparation / validation

private struct Prepared {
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

// MARK: - Child process state

private final class ServerProcess: @unchecked Sendable {
    let pid: pid_t
    let stdinFD: Int32
    let stdoutFD: Int32
    let executablePath: String
    let identity: LocalStdioFileIdentity
    let watched: [(path: String, identity: LocalStdioFileIdentity)]
    let configDigest: String
    let fingerprint: String

    // Owned by the thread holding the slot's io lock.
    var readBuffer: [UInt8] = []
    var scanFrom = 0
    var nextID = 0
    var chunk = [UInt8](repeating: 0, count: 64 * 1024)

    private let stateLock = NSLock()
    private var reaped = false
    private var fdsClosed = false
    private var _killRequested = false

    var killRequested: Bool { stateLock.withLock { _killRequested } }

    init(pid: pid_t, stdinFD: Int32, stdoutFD: Int32, executablePath: String,
         identity: LocalStdioFileIdentity, watched: [(path: String, identity: LocalStdioFileIdentity)],
         configDigest: String, fingerprint: String) {
        self.watched = watched
        self.pid = pid
        self.stdinFD = stdinFD
        self.stdoutFD = stdoutFD
        self.executablePath = executablePath
        self.identity = identity
        self.configDigest = configDigest
        self.fingerprint = fingerprint
    }

    /// True if the executable or any pinned artifact was replaced or modified on disk.
    func watchedFilesChanged() -> Bool {
        watched.contains { (try? LocalStdioExecutable.identity(path: $0.path)) != $0.identity }
    }

    /// One non-blocking write(2) admitted under the lock `killGroup()` takes, so a
    /// write can never begin after a kill or after the token was revoked.
    func admittedWrite(_ bytes: [UInt8], from offset: Int, count: Int, deadline: Deadline, token: MCPCancellationToken) throws -> (Int, Int32) {
        do {
            return try token.withAdmission {
                try stateLock.withLock {
                    if _killRequested || fdsClosed { throw LocalStdioError.stopped }
                    guard deadline.remainingMilliseconds() != nil else { throw LocalStdioError.timeout }
                    let n = bytes.withUnsafeBytes { write(stdinFD, $0.baseAddress! + offset, count) }
                    return (n, n < 0 ? errno : 0)
                }
            }
        } catch let failure as MCPFailure where failure.code == "cancelled" {
            throw LocalStdioError.stopped
        }
    }

    /// True while the child leader has not exited. If it has, it is reaped and
    /// the rest of its process group is killed immediately.
    func isRunning() -> Bool {
        stateLock.withLock {
            if reaped { return false }
            var status: Int32 = 0
            let r = waitpid(pid, &status, WNOHANG)
            if r == 0 || (r < 0 && errno == EINTR) { return true }
            // Exited (or ECHILD). The group id stays reserved while any member
            // lives, so this reaches surviving grandchildren and nothing else.
            _ = killpg(pid, SIGKILL)
            reaped = true
            return false
        }
    }

    /// Thread-safe. SIGKILLs the whole process group while the leader is still
    /// unreaped (so the pgid cannot have been recycled). Does not close fds.
    func killGroup() {
        stateLock.withLock {
            _killRequested = true
            if !reaped { _ = killpg(pid, SIGKILL) }
        }
    }

    /// Owner-only. Kills the group, closes pipes, reaps the leader.
    func finalize() {
        killGroup()
        let toClose: Bool = stateLock.withLock {
            defer { fdsClosed = true }
            return !fdsClosed
        }
        if toClose {
            close(stdinFD)
            close(stdoutFD)
        }
        while true {
            let done: Bool = stateLock.withLock {
                if reaped { return true }
                var status: Int32 = 0
                let r = waitpid(pid, &status, WNOHANG)
                if r == pid || (r < 0 && errno == ECHILD) { reaped = true; return true }
                return false
            }
            if done { return }
            usleep(1000)
        }
    }
}

// MARK: - Spawn

enum LocalStdioSpawn {
    struct Result { var pid: pid_t; var stdinFD: Int32; var stdoutFD: Int32 }

    private static let spawnLock = NSLock()
    private static let ignoreSIGPIPE: Void = { _ = signal(SIGPIPE, SIG_IGN) }()

    /// posix_spawn with POSIX_SPAWN_SETPGROUP (child is its own group leader
    /// from birth), default signal dispositions and empty signal mask, cwd "/",
    /// stdin/stdout on pipes, stderr on /dev/null, only explicit environment.
    static func spawn(path: String, arguments: [String], environment: [String: String]) throws -> Result {
        _ = ignoreSIGPIPE
        // Serialize so concurrently-created pipe ends are never inherited by a sibling spawn.
        spawnLock.lock()
        defer { spawnLock.unlock() }

        var inPipe: [Int32] = [-1, -1]   // child reads [0], parent writes [1]
        var outPipe: [Int32] = [-1, -1]  // parent reads [0], child writes [1]
        var succeeded = false
        defer {
            if !succeeded { for fd in inPipe + outPipe where fd >= 0 { close(fd) } }
        }
        try makePipe(&inPipe)
        try makePipe(&outPipe)
        // Never let a pipe end sit on 0/1/2: dup2(x, x) would keep CLOEXEC and break stdio.
        for i in 0..<2 {
            inPipe[i] = try liftAboveStdio(inPipe[i])
            outPipe[i] = try liftAboveStdio(outPipe[i])
        }

        #if canImport(Darwin)
        var fileActions: posix_spawn_file_actions_t? = nil
        var attr: posix_spawnattr_t? = nil
        #else
        var fileActions = posix_spawn_file_actions_t()
        var attr = posix_spawnattr_t()
        #endif
        guard posix_spawn_file_actions_init(&fileActions) == 0 else { throw LocalStdioError.spawnFailed(errno: errno) }
        defer { posix_spawn_file_actions_destroy(&fileActions) }
        guard posix_spawnattr_init(&attr) == 0 else { throw LocalStdioError.spawnFailed(errno: errno) }
        defer { posix_spawnattr_destroy(&attr) }

        var rc = posix_spawn_file_actions_adddup2(&fileActions, inPipe[0], 0)
        if rc == 0 { rc = posix_spawn_file_actions_adddup2(&fileActions, outPipe[1], 1) }
        if rc == 0 { rc = posix_spawn_file_actions_addopen(&fileActions, 2, "/dev/null", O_WRONLY, 0) }
        if rc == 0 { rc = posix_spawn_file_actions_addchdir_np(&fileActions, "/") }
        guard rc == 0 else { throw LocalStdioError.spawnFailed(errno: rc) }

        var flags = Int32(POSIX_SPAWN_SETPGROUP) | Int32(POSIX_SPAWN_SETSIGDEF) | Int32(POSIX_SPAWN_SETSIGMASK)
        #if canImport(Darwin)
        flags |= 0x4000 // POSIX_SPAWN_CLOEXEC_DEFAULT: only the dup2'd stdio survives exec
        #endif
        var allSignals = sigset_t()
        var noSignals = sigset_t()
        sigfillset(&allSignals)
        sigemptyset(&noSignals)
        rc = posix_spawnattr_setflags(&attr, Int16(flags))
        if rc == 0 { rc = posix_spawnattr_setpgroup(&attr, 0) }
        if rc == 0 { rc = posix_spawnattr_setsigdefault(&attr, &allSignals) }
        if rc == 0 { rc = posix_spawnattr_setsigmask(&attr, &noSignals) }
        #if os(macOS)
        // CLOEXEC covers descriptors, not Mach capabilities. Do not give the
        // server the helper's launchd/bootstrap namespace or exception handler
        // send rights. Seatbelt lookup denial alone cannot revoke an inherited
        // right. Apply before sandbox-exec too; there is no permissive retry if
        // its startup requires IPC. These resource-free children need stdio only.
        if rc == 0 { rc = mcp_spawn_reset_mach_ports(&attr) }
        #endif
        guard rc == 0 else { throw LocalStdioError.spawnFailed(errno: rc) }

        var argv: [UnsafeMutablePointer<CChar>?] = ([path] + arguments).map { strdup($0) }
        argv.append(nil)
        var envp: [UnsafeMutablePointer<CChar>?] = environment.sorted { $0.key < $1.key }.map { strdup("\($0.key)=\($0.value)") }
        envp.append(nil)
        defer {
            for p in argv { free(p) }
            for p in envp { free(p) }
        }

        // Registered Mach ports are a separate inherited table with no public
        // posix_spawn reset attribute. The dedicated helper drops them once at
        // startup. Never temporarily mutate a live host's table around spawn:
        // fail closed if trusted host code has introduced one since startup.
        rc = mcp_spawn_check_registered_ports()
        guard rc == 0 else { throw LocalStdioError.spawnFailed(errno: rc) }
        var pid: pid_t = 0
        rc = posix_spawn(&pid, path, &fileActions, &attr, argv, envp)
        guard rc == 0 else { throw LocalStdioError.spawnFailed(errno: rc) }

        // Parent keeps its ends only.
        close(inPipe[0]); inPipe[0] = -1
        close(outPipe[1]); outPipe[1] = -1
        let stdinFD = inPipe[1], stdoutFD = outPipe[0]
        _ = fcntl(stdinFD, F_SETFL, fcntl(stdinFD, F_GETFL) | O_NONBLOCK)
        _ = fcntl(stdoutFD, F_SETFL, fcntl(stdoutFD, F_GETFL) | O_NONBLOCK)
        #if canImport(Darwin)
        _ = fcntl(stdinFD, F_SETNOSIGPIPE, 1)
        #endif
        inPipe[1] = -1; outPipe[0] = -1 // ownership moved to the caller
        succeeded = true
        return Result(pid: pid, stdinFD: stdinFD, stdoutFD: stdoutFD)
    }

    private static func makePipe(_ fds: inout [Int32]) throws {
        // pipe2(O_CLOEXEC) is not exposed by Glibc's Swift module; the spawn lock plus
        // immediate FD_CLOEXEC (and CLOEXEC_DEFAULT on Darwin) closes the window for our own spawns.
        guard pipe(&fds) == 0 else { throw LocalStdioError.spawnFailed(errno: errno) }
        for fd in fds { _ = fcntl(fd, F_SETFD, FD_CLOEXEC) }
    }

    private static func liftAboveStdio(_ fd: Int32) throws -> Int32 {
        guard fd < 3 else { return fd }
        let moved = fcntl(fd, F_DUPFD_CLOEXEC, 3)
        guard moved >= 0 else { throw LocalStdioError.spawnFailed(errno: errno) }
        close(fd)
        return moved
    }
}

// MARK: - Time

private func monotonicNanos() -> UInt64 { DispatchTime.now().uptimeNanoseconds }

private struct Deadline {
    let end: UInt64
    init(seconds: TimeInterval) { end = monotonicNanos() &+ UInt64(seconds * 1_000_000_000) }
    /// nil when expired.
    func remainingMilliseconds() -> Int32? {
        let now = monotonicNanos()
        guard now < end else { return nil }
        return Int32(min(Int64((end - now) / 1_000_000) + 1, Int64(Int32.max)))
    }
}

// MARK: - JSON byte helpers

enum LocalStdioJSON {
    static func isWhitespace(_ b: UInt8) -> Bool { b == 0x20 || b == 0x0A || b == 0x0D || b == 0x09 }

    /// Removes insignificant whitespace outside strings from already-valid JSON,
    /// so the value fits on one line without otherwise changing a byte.
    static func minify(_ bytes: [UInt8]) -> [UInt8] {
        var out: [UInt8] = []
        out.reserveCapacity(bytes.count)
        var inString = false, escaped = false
        for b in bytes {
            if inString {
                out.append(b)
                if escaped { escaped = false } else if b == 0x5C { escaped = true } else if b == 0x22 { inString = false }
            } else if b == 0x22 {
                inString = true
                out.append(b)
            } else if !isWhitespace(b) {
                out.append(b)
            }
        }
        return out
    }

    /// Byte ranges of the values of a top-level JSON object's members. Input
    /// must already be validated JSON. Returns nil for non-objects or duplicate keys.
    static func topLevelMembers(_ b: [UInt8]) -> [String: Range<Int>]? {
        var i = 0
        func skipWS() { while i < b.count, isWhitespace(b[i]) { i += 1 } }
        func skipString() -> Bool {
            guard i < b.count, b[i] == 0x22 else { return false }
            i += 1
            while i < b.count {
                if b[i] == 0x5C { i += 2; continue }
                if b[i] == 0x22 { i += 1; return true }
                i += 1
            }
            return false
        }
        func skipValue() -> Bool {
            guard i < b.count else { return false }
            switch b[i] {
            case 0x22: return skipString()
            case 0x7B, 0x5B:
                var depth = 0
                while i < b.count {
                    switch b[i] {
                    case 0x22: if !skipString() { return false }; continue
                    case 0x7B, 0x5B: depth += 1
                    case 0x7D, 0x5D: depth -= 1
                    default: break
                    }
                    i += 1
                    if depth == 0 { return true }
                }
                return false
            default:
                while i < b.count, b[i] != 0x2C, b[i] != 0x7D, b[i] != 0x5D, !isWhitespace(b[i]) { i += 1 }
                return true
            }
        }

        var members: [String: Range<Int>] = [:]
        skipWS()
        guard i < b.count, b[i] == 0x7B else { return nil }
        i += 1
        while true {
            skipWS()
            guard i < b.count else { return nil }
            if b[i] == 0x7D { return members }
            let keyStart = i
            guard skipString() else { return nil }
            let rawKey = Array(b[(keyStart + 1)..<(i - 1)])
            let key: String
            if rawKey.contains(0x5C) {
                guard let decoded = try? JSONSerialization.jsonObject(with: Data(b[keyStart..<i]), options: [.fragmentsAllowed]) as? String else { return nil }
                key = decoded
            } else {
                key = String(decoding: rawKey, as: UTF8.self)
            }
            skipWS()
            guard i < b.count, b[i] == 0x3A else { return nil }
            i += 1
            skipWS()
            let valueStart = i
            guard skipValue() else { return nil }
            guard members.updateValue(valueStart..<i, forKey: key) == nil else { return nil }
            skipWS()
            guard i < b.count else { return nil }
            if b[i] == 0x2C { i += 1 }
        }
    }
}

// MARK: - SHA-256 shim (CryptoKit → swift-crypto → portable)

#if canImport(CryptoKit) || canImport(Crypto)
struct LocalSHA256 {
    private var inner = SHA256()
    mutating func update(_ bytes: UnsafeRawBufferPointer) { inner.update(bufferPointer: bytes) }
    mutating func finalizeHex() -> String {
        inner.finalize().map { String(format: "%02x", $0) }.joined()
    }
}
#else
/// Portable FIPS 180-4 implementation used only when neither CryptoKit nor
/// swift-crypto is importable (e.g. a bare Linux toolchain).
struct LocalSHA256 {
    private static let k: [UInt32] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ]
    private var state: [UInt32] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ]
    private var pending: [UInt8] = []
    private var total: UInt64 = 0

    mutating func update(_ p: UnsafeRawBufferPointer) {
        total &+= UInt64(p.count)
        var i = 0
        if !pending.isEmpty {
            while i < p.count, pending.count < 64 { pending.append(p[i]); i += 1 }
            if pending.count == 64 {
                let block = pending
                block.withUnsafeBytes { compress($0, at: 0) }
                pending.removeAll(keepingCapacity: true)
            }
        }
        while i + 64 <= p.count { compress(p, at: i); i += 64 }
        while i < p.count { pending.append(p[i]); i += 1 }
    }

    mutating func finalizeHex() -> String {
        let bitLength = total &* 8
        var tail: [UInt8] = [0x80]
        let padding = (56 - (Int(total % 64) + 1) + 64) % 64
        tail += [UInt8](repeating: 0, count: padding)
        for shift in stride(from: 56, through: 0, by: -8) { tail.append(UInt8(truncatingIfNeeded: bitLength >> UInt64(shift))) }
        let savedTotal = total
        tail.withUnsafeBytes { update($0) }
        total = savedTotal
        return state.map { String(format: "%08x", $0) }.joined()
    }

    private mutating func compress(_ p: UnsafeRawBufferPointer, at off: Int) {
        @inline(__always) func rotr(_ x: UInt32, _ n: UInt32) -> UInt32 { (x >> n) | (x << (32 - n)) }
        var a = state[0], b = state[1], c = state[2], d = state[3]
        var e = state[4], f = state[5], g = state[6], h = state[7]
        withUnsafeTemporaryAllocation(of: UInt32.self, capacity: 64) { w in
            for t in 0..<16 {
                let o = off + t * 4
                w[t] = UInt32(p[o]) << 24 | UInt32(p[o + 1]) << 16 | UInt32(p[o + 2]) << 8 | UInt32(p[o + 3])
            }
            for t in 16..<64 {
                let s0 = rotr(w[t - 15], 7) ^ rotr(w[t - 15], 18) ^ (w[t - 15] >> 3)
                let s1 = rotr(w[t - 2], 17) ^ rotr(w[t - 2], 19) ^ (w[t - 2] >> 10)
                w[t] = w[t - 16] &+ s0 &+ w[t - 7] &+ s1
            }
            Self.k.withUnsafeBufferPointer { k in
                for t in 0..<64 {
                    let s1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)
                    let ch = (e & f) ^ (~e & g)
                    let t1 = h &+ s1 &+ ch &+ k[t] &+ w[t]
                    let s0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)
                    let maj = (a & b) ^ (a & c) ^ (b & c)
                    let t2 = s0 &+ maj
                    h = g; g = f; f = e; e = d &+ t1; d = c; c = b; b = a; a = t1 &+ t2
                }
            }
        }
        state[0] = state[0] &+ a; state[1] = state[1] &+ b; state[2] = state[2] &+ c; state[3] = state[3] &+ d
        state[4] = state[4] &+ e; state[5] = state[5] &+ f; state[6] = state[6] &+ g; state[7] = state[7] &+ h
    }
}
#endif

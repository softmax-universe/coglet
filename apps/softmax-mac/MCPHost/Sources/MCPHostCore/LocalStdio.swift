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

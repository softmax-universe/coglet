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

// MARK: - Child process state

final class ServerProcess: @unchecked Sendable {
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

func monotonicNanos() -> UInt64 { DispatchTime.now().uptimeNanoseconds }

struct Deadline {
    let end: UInt64
    init(seconds: TimeInterval) { end = monotonicNanos() &+ UInt64(seconds * 1_000_000_000) }
    /// nil when expired.
    func remainingMilliseconds() -> Int32? {
        let now = monotonicNanos()
        guard now < end else { return nil }
        return Int32(min(Int64((end - now) / 1_000_000) + 1, Int64(Int32.max)))
    }
}

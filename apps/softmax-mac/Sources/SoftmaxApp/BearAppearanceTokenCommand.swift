import Darwin
import Foundation

/// Read-only existing-login token collection. Never logs stdout or launches login.
enum BearAppearanceTokenCommand {
    static let maximumOutputBytes = 65_536

    enum Failure: Error { case launch, io, timedOut, oversized, exited, cleanup, cancelled }

    struct Configuration: Sendable {
        var path: String? = nil
        var timeout: TimeInterval = 10
        var cleanupGrace: TimeInterval = 0.15
        var maximumBytes: Int = BearAppearanceTokenCommand.maximumOutputBytes
    }

    /// Detached blocking work must explicitly inherit cancellation from its caller.
    static func collect(_ configuration: Configuration = Configuration()) async -> Data? {
        guard !Task.isCancelled else { return nil }
        let worker = Task.detached(priority: .utility) { () -> Data? in
            let home = FileManager.default.homeDirectoryForCurrentUser
                .appendingPathComponent(".local/bin/cloudflared").path
            guard let path = configuration.path ?? ["/opt/homebrew/bin/cloudflared", "/usr/local/bin/cloudflared", home]
                .first(where: FileManager.default.isExecutableFile(atPath:)) else { return nil }
            return try? run(path: path, timeout: configuration.timeout,
                            cleanupGrace: configuration.cleanupGrace, maximumBytes: configuration.maximumBytes)
        }
        return await withTaskCancellationHandler {
            let data = await worker.value
            return Task.isCancelled ? nil : data
        } onCancel: { worker.cancel() }
    }

    /// Monotonic deadline includes reading AND child exit, followed by at most
    /// 150 ms TERM grace + 150 ms KILL/reap grace. Nonblocking reads never wait for EOF
    /// from a descendant. A private process group lets escalation reach descendants too.
    static func run(path: String, timeout: TimeInterval = 10,
                    cleanupGrace: TimeInterval = 0.15,
                    maximumBytes: Int = BearAppearanceTokenCommand.maximumOutputBytes) throws -> Data {
        guard !Task.isCancelled else { throw Failure.cancelled }
        guard maximumBytes >= 0, timeout.isFinite, timeout >= 0,
              cleanupGrace.isFinite, cleanupGrace >= 0 else { throw Failure.launch }
        let start = ProcessInfo.processInfo.systemUptime
        var descriptors: [Int32] = [-1, -1]
        guard pipe(&descriptors) == 0 else { throw Failure.io }
        let reader = descriptors[0], writer = descriptors[1]
        defer { for fd in descriptors where fd >= 0 { close(fd) } }
        guard fcntl(reader, F_SETFD, FD_CLOEXEC) == 0,
              fcntl(writer, F_SETFD, FD_CLOEXEC) == 0,
              fcntl(reader, F_SETFL, O_NONBLOCK) == 0 else { throw Failure.io }

        var actions: posix_spawn_file_actions_t?
        var attributes: posix_spawnattr_t?
        guard posix_spawn_file_actions_init(&actions) == 0 else { throw Failure.launch }
        defer { posix_spawn_file_actions_destroy(&actions) }
        guard posix_spawnattr_init(&attributes) == 0 else { throw Failure.launch }
        defer { posix_spawnattr_destroy(&attributes) }
        // The spawning thread may block or ignore signals, which a child would inherit and
        // so never see TERM. No app descriptor other than the three below reaches it.
        var noSignals = sigset_t()
        var allSignals = sigset_t()
        sigemptyset(&noSignals)
        sigfillset(&allSignals)
        let flags = Int16(POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT
            | POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF)
        guard posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0) == 0,
              posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0) == 0,
              posix_spawn_file_actions_adddup2(&actions, writer, STDOUT_FILENO) == 0,
              posix_spawnattr_setflags(&attributes, flags) == 0,
              posix_spawnattr_setsigmask(&attributes, &noSignals) == 0,
              posix_spawnattr_setsigdefault(&attributes, &allSignals) == 0,
              posix_spawnattr_setpgroup(&attributes, 0) == 0 else { throw Failure.launch }
        let words: [String] = [path, "access", "token", "--app=https://cogora.nexus.softmax.com"]
        var argv: [UnsafeMutablePointer<CChar>?] = words.map { strdup($0) }
        var env: [UnsafeMutablePointer<CChar>?] = ProcessInfo.processInfo.environment
            .map { strdup("\($0.key)=\($0.value)") }
        defer { argv.forEach { free($0) }; env.forEach { free($0) } }
        argv.append(nil)
        env.append(nil)
        var pid: pid_t = 0
        guard posix_spawn(&pid, path, &actions, &attributes, &argv, &env) == 0 else { throw Failure.launch }
        // Release the parent's writer now, not at EOF. Keep its descriptor out of defer's
        // ownership to avoid closing a subsequently reused descriptor.
        close(writer)
        descriptors[1] = -1

        var reaped = false
        var status: Int32 = 0
        func reap() {
            if !reaped { reaped = waitpid(pid, &status, WNOHANG) == pid }
        }
        func groupExists() -> Bool { kill(-pid, 0) == 0 || errno == EPERM }
        func settle(until end: TimeInterval) {
            repeat {
                reap()
                if reaped && !groupExists() { return }
                usleep(5_000)
            } while ProcessInfo.processInfo.systemUptime < end
        }
        func cleanup() -> Bool {
            // Signal the group even when the direct child has already exited.
            kill(-pid, SIGTERM)
            if !reaped { kill(pid, SIGTERM) }
            settle(until: ProcessInfo.processInfo.systemUptime + cleanupGrace)
            if groupExists() { kill(-pid, SIGKILL) }
            if !reaped { kill(pid, SIGKILL) }
            settle(until: ProcessInfo.processInfo.systemUptime + cleanupGrace)
            reap()
            return reaped && !groupExists()
        }

        var data = Data()
        var bytes = [UInt8](repeating: 0, count: 16_384)
        var eof = false
        var failure: Failure?
        while true {
            if Task.isCancelled { failure = .cancelled; break }
            reap()
            if reaped && status != 0 { failure = .exited; break }
            if eof && reaped { break }
            if ProcessInfo.processInfo.systemUptime - start >= timeout { failure = .timedOut; break }
            let count = bytes.withUnsafeMutableBytes { read(reader, $0.baseAddress!, $0.count) }
            if count > 0 {
                if count > maximumBytes - data.count { failure = .oversized; break }
                data.append(contentsOf: bytes.prefix(count))
            } else if count == 0 {
                eof = true
                usleep(5_000)
            } else if errno == EAGAIN || errno == EINTR {
                usleep(5_000)
            } else { failure = .io; break }
        }
        // No reader thread or open pipe survives failure, even if a descendant has
        // moved out of the original group. Never wait for that descendant's EOF.
        close(reader)
        descriptors[0] = -1
        let cleaned = cleanup()
        if let failure { throw failure }
        guard cleaned else { throw Failure.cleanup }
        return data
    }
}

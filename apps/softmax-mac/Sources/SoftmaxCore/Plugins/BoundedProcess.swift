#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif
import Foundation

/// Runs one program without a shell, bounded in time and output. It gets a process group of its
/// own, so that a deadline or a cancel also kills what it started, and neither waits for a program
/// that keeps the output pipe open.
public enum BoundedProcess {
    /// Its output, or nil when it did not start, failed, ran too long or was cancelled.
    public static func run(_ tool: String, _ arguments: [String], seconds: Double = 20) async -> String? {
        let child = Child()
        return await withTaskCancellationHandler {
            if Task.isCancelled { child.stop() }
            let output = await Task.detached { child.run([tool] + arguments, seconds: seconds) }.value
            return Task.isCancelled ? nil : output
        } onCancel: { child.stop() }
    }

    private final class Child: @unchecked Sendable {
        private let lock = NSLock()
        /// The process group, while the call lasts.
        private var group: pid_t = 0
        private var stopped = false

        private var killed: Bool { lock.withLock { stopped } }

        /// SIGKILL, which a program cannot ignore. Before the start, it prevents it.
        func stop() {
            lock.withLock {
                stopped = true
                if group > 0 { _ = kill(-group, SIGKILL) }
            }
        }

        func run(_ command: [String], seconds: Double) -> String? {
            var ends: [Int32] = [-1, -1]
            guard pipe(&ends) == 0 else { return nil }
            defer { close(ends[0]) }
            _ = fcntl(ends[0], F_SETFD, FD_CLOEXEC)
            _ = fcntl(ends[1], F_SETFD, FD_CLOEXEC)
            let pid = lock.withLock { () -> pid_t in
                guard !stopped else { return 0 }
                group = Self.spawn(command, output: ends[1])
                return group
            }
            close(ends[1])
            guard pid > 0 else { return nil }
            defer { lock.withLock { group = 0 } }
            let limit = DispatchWorkItem { self.stop() }
            DispatchQueue.global().asyncAfter(deadline: .now() + seconds, execute: limit)
            defer { limit.cancel() }

            var output = Data(), buffer = [UInt8](repeating: 0, count: 65_536)
            var status: Int32 = -1, exited = false, ended = false
            while true {
                // Asked before the poll: what it wrote before it ended is then there to read.
                if !exited { exited = waitpid(pid, &status, WNOHANG) == pid }
                if exited && killed { break }
                var ready = pollfd(fd: ends[0], events: Int16(POLLIN), revents: 0)
                if !ended && !killed && poll(&ready, 1, 20) > 0 {
                    let count = read(ends[0], &buffer, buffer.count)
                    if count <= 0 { ended = true }
                    else if output.count < 262_144 { output.append(contentsOf: buffer[0..<count]) }
                } else if exited {
                    break
                } else {
                    usleep(10_000)
                }
            }
            guard !killed, status == 0 else { return nil }
            return String(decoding: output, as: UTF8.self)
        }

        /// The new process, which leads its own group, or 0.
        private static func spawn(_ command: [String], output: Int32) -> pid_t {
            #if canImport(Darwin)
            var actions: posix_spawn_file_actions_t?
            var attributes: posix_spawnattr_t?
            let flags = POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT
            #else
            var actions = posix_spawn_file_actions_t()
            var attributes = posix_spawnattr_t()
            let flags = POSIX_SPAWN_SETPGROUP
            #endif
            posix_spawn_file_actions_init(&actions)
            posix_spawnattr_init(&attributes)
            defer {
                posix_spawn_file_actions_destroy(&actions)
                posix_spawnattr_destroy(&attributes)
            }
            posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0)
            posix_spawn_file_actions_adddup2(&actions, output, 1)
            posix_spawn_file_actions_addopen(&actions, 2, "/dev/null", O_WRONLY, 0)
            posix_spawnattr_setflags(&attributes, Int16(flags))
            posix_spawnattr_setpgroup(&attributes, 0)
            var argv = command.map { strdup($0) } + [nil]
            var environment = ProcessInfo.processInfo.environment.map { strdup("\($0.key)=\($0.value)") } + [nil]
            defer { (argv + environment).forEach { free($0) } }
            var pid: pid_t = 0
            let failed = posix_spawn(&pid, command[0], &actions, &attributes, &argv, &environment)
            return failed == 0 ? pid : 0
        }
    }
}

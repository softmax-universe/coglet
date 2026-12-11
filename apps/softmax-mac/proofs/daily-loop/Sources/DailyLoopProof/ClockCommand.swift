import Darwin
import Foundation

/// The proof owns the entire short-lived SSH query group, not just its wrapper.
func runClockCommand(_ executable: URL) throws -> Data {
    let output = Pipe()
    defer { try? output.fileHandleForReading.close(); try? output.fileHandleForWriting.close() }
    var actions: posix_spawn_file_actions_t?
    var attributes: posix_spawnattr_t?
    guard posix_spawn_file_actions_init(&actions) == 0 else { throw ClockCommandError() }
    defer { posix_spawn_file_actions_destroy(&actions) }
    guard posix_spawnattr_init(&attributes) == 0 else { throw ClockCommandError() }
    defer { posix_spawnattr_destroy(&attributes) }
    guard posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0) == 0,
          posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0) == 0,
          posix_spawn_file_actions_adddup2(&actions, output.fileHandleForWriting.fileDescriptor, STDOUT_FILENO) == 0,
          posix_spawn_file_actions_addclose(&actions, output.fileHandleForReading.fileDescriptor) == 0,
          posix_spawn_file_actions_addclose(&actions, output.fileHandleForWriting.fileDescriptor) == 0,
          posix_spawnattr_setflags(&attributes, Int16(POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT)) == 0,
          posix_spawnattr_setpgroup(&attributes, 0) == 0 else { throw ClockCommandError() }
    let path = strdup(executable.path)!
    defer { free(path) }
    var argv: [UnsafeMutablePointer<CChar>?] = [path, nil]
    var pid: pid_t = 0
    guard posix_spawn(&pid, path, &actions, &attributes, &argv, environ) == 0 else { throw ClockCommandError() }
    var reaped = false
    defer {
        // Include descendants even when the wrapper already exited.
        _ = kill(-pid, SIGKILL)
        if !reaped { var status: Int32 = 0; while waitpid(pid, &status, 0) < 0 && errno == EINTR {} }
    }
    try output.fileHandleForWriting.close()
    let fd = output.fileHandleForReading.fileDescriptor
    guard fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK) == 0 else { throw ClockCommandError() }
    let until = ProcessInfo.processInfo.systemUptime + 1
    var data = Data()
    var buffer = [UInt8](repeating: 0, count: 8193)
    var status: Int32 = 0
    while ProcessInfo.processInfo.systemUptime < until {
        let count = Darwin.read(fd, &buffer, buffer.count)
        if count > 0 { data.append(contentsOf: buffer.prefix(count)) }
        else if count < 0 && errno != EAGAIN && errno != EINTR { throw ClockCommandError() }
        guard data.count <= 8192 else { throw ClockCommandError() }
        if !reaped {
            let result = waitpid(pid, &status, WNOHANG)
            if result == pid { reaped = true }
            else if result < 0 && errno != EINTR { throw ClockCommandError() }
        }
        if reaped && count == 0 {
            guard status == 0 else { throw ClockCommandError() }
            return data
        }
        usleep(1000)
    }
    throw ClockCommandError()
}
struct ClockCommandError: Error {}

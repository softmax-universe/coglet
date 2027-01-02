import Foundation
import SoftmaxCore
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Set when the caller no longer wants the result. Blocking loops look at it.
final class StopFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var stopped = false
    func stop() { lock.withLock { stopped = true } }
    var isSet: Bool { lock.withLock { stopped } }
}

/// The system calls, by names that no method hides.
func readDescriptor(_ descriptor: Int32, into buffer: inout [UInt8]) -> Int {
    buffer.withUnsafeMutableBytes { read(descriptor, $0.baseAddress, $0.count) }
}
func writeDescriptor(_ descriptor: Int32, _ bytes: UnsafeRawPointer?, _ count: Int) -> Int { write(descriptor, bytes, count) }

/// Runs blocking work on a background queue, so the awaiting actor is free at once.
/// Cancelling the awaiting task sets the flag.
func offMain<T: Sendable>(_ work: @escaping @Sendable (StopFlag) -> T) async -> T {
    let flag = StopFlag()
    return await withTaskCancellationHandler {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async { continuation.resume(returning: work(flag)) }
        }
    } onCancel: { flag.stop() }
}

/// The newest bytes of a stream.
struct OutputTail {
    let limit: Int
    private(set) var data = Data()
    private(set) var dropped = false
    mutating func append(_ bytes: some Collection<UInt8>) {
        data.append(contentsOf: bytes)
        if data.count > limit {
            data = Data(data.suffix(limit))
            dropped = true
        }
    }
    /// Takes the oldest text that fits `budget` JSON bytes. An unfinished character stays, unless `final`.
    mutating func take(_ budget: Int, final: Bool) -> (text: String, dropped: Bool) {
        var end = data.startIndex
        var used = 0
        while end < data.endIndex, used + ToolText.cost(data[end]) <= budget {
            used += ToolText.cost(data[end])
            end += 1
        }
        if end < data.endIndex || !final {
            var start = end
            while start > data.startIndex, end - start < 3, data[start - 1] & 0xC0 == 0x80 { start -= 1 }
            if start > data.startIndex, data[start - 1] >= 0xC0 {
                let lead = data[start - 1]
                let width = lead >= 0xF0 ? 4 : lead >= 0xE0 ? 3 : 2
                if end - start + 1 < width { end = start - 1 }
            }
        }
        // Malformed bytes decode to longer replacement characters, so measure again.
        let text = ToolText.fit(String(decoding: data[data.startIndex..<end], as: UTF8.self), budget)
        data = Data(data[end...])
        defer { dropped = false }
        return (text.text, dropped || text.cut)
    }
}

/// A child in its own process group, and C strings for its start.
enum ChildProcess {
    /// What `zsh -l` needs. The app's own environment is not passed on.
    static func environment(_ extra: [String: String]) -> [String: String] {
        let home = NSHomeDirectory()
        return ["PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": home, "USER": NSUserName(),
                "LANG": "en_US.UTF-8", "TERM": "xterm-256color", "SHELL": "/bin/zsh",
                "TMPDIR": NSTemporaryDirectory()].merging(extra) { $1 }
    }

    static func expand(_ path: String) -> String {
        if path == "~" { return NSHomeDirectory() }
        if path.hasPrefix("~/") { return NSHomeDirectory() + path.dropFirst(1) }
        return path.hasPrefix("/") ? path : NSHomeDirectory() + "/" + path
    }

    static func isDirectory(_ path: String) -> Bool {
        var directory: ObjCBool = false
        return FileManager.default.fileExists(atPath: path, isDirectory: &directory) && directory.boolValue
    }

    static func withStrings<T>(_ strings: [String], _ body: (inout [UnsafeMutablePointer<CChar>?]) -> T) -> T {
        var pointers = strings.map { strdup($0) } + [nil]
        defer { pointers.forEach { free($0) } }
        return body(&pointers)
    }

    static func pipeEnds() -> (read: Int32, write: Int32)? {
        var ends: [Int32] = [-1, -1]
        guard pipe(&ends) == 0 else { return nil }
        for end in ends { _ = fcntl(end, F_SETFD, FD_CLOEXEC) }
        return (ends[0], ends[1])
    }

    static func setNonblocking(_ descriptor: Int32) { _ = fcntl(descriptor, F_SETFL, fcntl(descriptor, F_GETFL) | O_NONBLOCK) }

    /// Starts `arguments[0]` with the three pipe ends as its standard streams. Nil when it cannot start.
    static func spawn(_ arguments: [String], environment: [String: String], directory: String,
                      standard: [Int32]) -> pid_t? {
        #if canImport(Darwin)
        var actions: posix_spawn_file_actions_t?
        var attributes: posix_spawnattr_t?
        let flags = Int16(POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF)
        #else
        var actions = posix_spawn_file_actions_t()
        var attributes = posix_spawnattr_t()
        let flags = Int16(POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF)
        #endif
        guard posix_spawn_file_actions_init(&actions) == 0 else { return nil }
        defer { posix_spawn_file_actions_destroy(&actions) }
        guard posix_spawnattr_init(&attributes) == 0 else { return nil }
        defer { posix_spawnattr_destroy(&attributes) }
        var none = sigset_t(), defaults = sigset_t()
        sigemptyset(&none)
        sigemptyset(&defaults)
        sigaddset(&defaults, SIGPIPE)
        posix_spawnattr_setflags(&attributes, flags)
        posix_spawnattr_setpgroup(&attributes, 0)
        posix_spawnattr_setsigmask(&attributes, &none)
        posix_spawnattr_setsigdefault(&attributes, &defaults)
        for (target, source) in standard.enumerated() {
            posix_spawn_file_actions_adddup2(&actions, source, Int32(target))
        }
        guard posix_spawn_file_actions_addchdir_np(&actions, directory) == 0 else { return nil }
        var pid: pid_t = 0
        let started = withStrings(arguments) { argv in
            withStrings(environment.map { "\($0.key)=\($0.value)" }) { env in
                posix_spawn(&pid, arguments[0], &actions, &attributes, &argv, &env) == 0
            }
        }
        return started && pid > 0 ? pid : nil
    }

    static func exitCode(_ status: Int32) -> Int {
        let signal = status & 0x7f
        return Int(signal == 0 ? (status >> 8) & 0xff : 128 + signal)
    }

    struct Finished {
        var stdout: OutputTail, stderr: OutputTail
        var exit = -1
        var timedOut = false, stopped = false
    }

    /// Runs one program to its end. At the timeout, or when `stop` is set, the whole group is killed.
    static func run(_ arguments: [String], environment: [String: String], directory: String, input: Data = Data(),
                    timeoutMilliseconds: Int, stop: StopFlag) -> Finished? {
        var result = Finished(stdout: OutputTail(limit: 60_000), stderr: OutputTail(limit: 30_000))
        guard !stop.isSet else { result.stopped = true; return result }
        guard let stdin = pipeEnds() else { return nil }
        guard let stdout = pipeEnds() else { close(stdin.read); close(stdin.write); return nil }
        guard let stderr = pipeEnds() else {
            [stdin.read, stdin.write, stdout.read, stdout.write].forEach { close($0) }
            return nil
        }
        var writing: Int32 = stdin.write
        defer {
            if writing >= 0 { close(writing) }
            close(stdout.read); close(stderr.read)
        }
        let pid = spawn(arguments, environment: environment, directory: directory,
                        standard: [stdin.read, stdout.write, stderr.write])
        close(stdin.read); close(stdout.write); close(stderr.write)
        guard let pid else { return nil }
        [writing, stdout.read, stderr.read].forEach(setNonblocking)
        #if canImport(Darwin)
        _ = fcntl(writing, F_SETNOSIGPIPE, 1)
        #endif
        var sent = input.startIndex
        var buffer = [UInt8](repeating: 0, count: 8192)
        func drain(_ descriptor: Int32, into tail: inout OutputTail) {
            // Bounded, so that a program that never stops writing cannot hold off the timeout.
            for _ in 0..<32 {
                let count = readDescriptor(descriptor, into: &buffer)
                guard count > 0 else { return }
                tail.append(buffer.prefix(count))
            }
        }
        let deadline = ContinuousClock.now.advanced(by: .milliseconds(timeoutMilliseconds))
        var status: Int32 = 0
        while true {
            if writing >= 0 {
                if sent < input.endIndex {
                    let count = input[sent...].withUnsafeBytes { writeDescriptor(writing, $0.baseAddress, $0.count) }
                    if count > 0 { sent += count }
                }
                if sent >= input.endIndex { close(writing); writing = -1 }
            }
            drain(stdout.read, into: &result.stdout)
            drain(stderr.read, into: &result.stderr)
            let done = waitpid(pid, &status, WNOHANG)
            if done == pid { result.exit = exitCode(status); break }
            if done < 0 && errno != EINTR { break }
            result.stopped = stop.isSet
            result.timedOut = !result.stopped && ContinuousClock.now >= deadline
            if result.stopped || result.timedOut {
                killpg(pid, SIGKILL)
                while waitpid(pid, &status, 0) < 0 && errno == EINTR {}
                result.exit = exitCode(status)
                break
            }
            usleep(5_000)
        }
        drain(stdout.read, into: &result.stdout)
        drain(stderr.read, into: &result.stderr)
        return result
    }
}

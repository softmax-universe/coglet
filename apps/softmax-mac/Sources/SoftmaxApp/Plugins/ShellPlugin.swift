import Foundation
import SoftmaxCore
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// One program on its own terminal. A thread reads it until it ends.
final class TerminalSession: @unchecked Sendable {
    let id = UUID().uuidString.lowercased()
    private let lock = NSCondition()
    private let pid: pid_t
    private var master: Int32
    private var output = OutputTail(limit: 65_536)
    private var exit: Int?
    private var killed = false

    init?(arguments: [String], environment: [String: String], directory: String) {
        var master: Int32 = -1
        // Everything the child needs is built before the fork: it may only make system calls.
        let path = strdup(arguments[0]), folder = strdup(directory)
        var argv = arguments.map { strdup($0) } + [nil]
        var env = environment.map { strdup("\($0.key)=\($0.value)") } + [nil]
        defer { free(path); free(folder); argv.forEach { free($0) }; env.forEach { free($0) } }
        guard let path, let folder else { return nil }
        var size = winsize(ws_row: 40, ws_col: 120, ws_xpixel: 0, ws_ypixel: 0)
        let highest = Int32(min(getdtablesize(), 10_240))
        var none = sigset_t()
        sigemptyset(&none)
        let child = argv.withUnsafeMutableBufferPointer { argv in
            env.withUnsafeMutableBufferPointer { env -> pid_t in
                let child = forkpty(&master, nil, nil, &size)
                if child == 0 {
                    // No descriptor of the app, such as its sockets, may reach the program.
                    var descriptor: Int32 = 3
                    while descriptor < highest { close(descriptor); descriptor += 1 }
                    sigprocmask(SIG_SETMASK, &none, nil)
                    signal(SIGPIPE, SIG_DFL)
                    if chdir(folder) == 0 { execve(path, argv.baseAddress!, env.baseAddress!) }
                    _exit(127)
                }
                return child
            }
        }
        guard child > 0 else { return nil }
        pid = child
        self.master = master
        _ = fcntl(master, F_SETFD, FD_CLOEXEC)
        ChildProcess.setNonblocking(master)
        Thread.detachNewThread { [self] in pump() }
    }

    private func pump() {
        var buffer = [UInt8](repeating: 0, count: 8192)
        var status: Int32 = 0
        while true {
            var ready = pollfd(fd: master, events: Int16(POLLIN), revents: 0)
            _ = poll(&ready, 1, 50)
            lock.lock()
            var received = false
            for _ in 0..<32 {
                let count = readDescriptor(master, into: &buffer)
                guard count > 0 else { break }
                output.append(buffer.prefix(count))
                received = true
            }
            // Reaped only under the lock, so `kill` never signals a number that was given away.
            let done = waitpid(pid, &status, WNOHANG)
            if done == pid || (done < 0 && errno != EINTR) {
                exit = ChildProcess.exitCode(status)
                close(master)
                master = -1
            }
            let over = exit != nil
            if received || over { lock.broadcast() }
            lock.unlock()
            if over { return }
            // A hung up terminal polls as ready at once. Do not spin until the exit arrives.
            if !received { usleep(5_000) }
        }
    }

    var isRunning: Bool { lock.lock(); defer { lock.unlock() }; return exit == nil }

    /// Output since the last read. Waits for the first of it, then for a short silence.
    func read(waitMilliseconds: Int, stop: StopFlag) -> [String: Any] {
        let deadline = Date(timeIntervalSinceNow: Double(waitMilliseconds) / 1000)
        lock.lock(); defer { lock.unlock() }
        var quiet: Date?
        var seen = 0
        while exit == nil && !stop.isSet && Date() < deadline {
            if output.data.count != seen {
                seen = output.data.count
                quiet = Date(timeIntervalSinceNow: 0.2)
            } else if let quiet, Date() >= quiet { break }
            _ = lock.wait(until: min(deadline, Date(timeIntervalSinceNow: 0.05)))
        }
        let taken = output.take(40_000, final: exit != nil)
        var answer: [String: Any] = ["session": id, "output": taken.text, "truncated": taken.dropped,
                                     "running": exit == nil, "more": !output.data.isEmpty]
        if let exit { answer["exit_code"] = exit }
        return answer
    }

    func write(_ text: String, stop: StopFlag) -> Bool {
        let bytes = Array(text.utf8)
        var sent = 0
        let deadline = Date(timeIntervalSinceNow: 2)
        while sent < bytes.count, !stop.isSet, Date() < deadline {
            lock.lock()
            guard exit == nil else { lock.unlock(); return false }
            let count = bytes[sent...].withUnsafeBytes { writeDescriptor(master, $0.baseAddress, $0.count) }
            lock.unlock()
            if count > 0 { sent += count } else { usleep(5_000) }
        }
        return sent == bytes.count
    }

    /// Kills the group of the program and of the job in the foreground of its terminal.
    func kill() {
        lock.lock(); defer { lock.unlock() }
        guard exit == nil, !killed else { return }
        killed = true
        let foreground = tcgetpgrp(master)
        if foreground > 1, foreground != pid { killpg(foreground, SIGKILL) }
        killpg(pid, SIGKILL)
    }
}

/// `shell.*`: commands and terminal sessions. Offered only while the Shell & Terminal switch is on.
@MainActor final class ShellPlugin: SoftmaxPlugin, ComputerExecuting {
    static let maximumSessions = 8
    let descriptor = ComputerUseCapability.shell.descriptor
    private let shell: String
    private var sessions: [String: TerminalSession] = [:]
    /// Moves on at every switch off, so that a session that was still starting is not kept.
    private var generation = 0

    init(shell: String = "/bin/zsh") { self.shell = shell }

    func activate() {}
    func deactivate() {
        generation += 1
        sessions.values.forEach { $0.kill() }
        sessions = [:]
    }

    var sessionCount: Int { sessions.count }

    func execute(_ call: ComputerCall) async -> ComputerReply {
        switch call {
        case .exec(let command): return await run(command)
        case .start(let command): return await start(command)
        case .read(let id, let wait):
            guard let session = sessions[id] else { return Self.unknown }
            return await offMain { ComputerReply(session.read(waitMilliseconds: wait, stop: $0)) }
        case .write(let id, let input, let wait):
            guard let session = sessions[id] else { return Self.unknown }
            return await offMain { stop in
                guard session.write(input, stop: stop) else {
                    return .error("NotWritten", "The session has ended or does not take input. Read it to see why.")
                }
                return ComputerReply(session.read(waitMilliseconds: wait, stop: stop))
            }
        case .kill(let id):
            guard let session = sessions.removeValue(forKey: id) else { return Self.unknown }
            session.kill()
            return ComputerReply(["killed": true])
        default: return .error("Unsupported", "Not a shell call.")
        }
    }

    private static let unknown = ComputerReply.error("Unknown", "No such session. Start one with shell_start.")

    private func arguments(_ command: ShellCommand) -> [String]? {
        if let line = command.command { return [shell, "-lc", line] }
        guard let program = command.argv.first else { return [shell, "-l"] }
        if program.contains("/") { return [ChildProcess.expand(program)] + command.argv.dropFirst() }
        return ["/usr/bin/env"] + command.argv
    }

    private func run(_ command: ShellCommand) async -> ComputerReply {
        let directory = ChildProcess.expand(command.directory ?? "~")
        guard ChildProcess.isDirectory(directory) else { return .error("NoDirectory", "cwd is not a folder.") }
        guard let arguments = arguments(command) else { return .error("Unavailable", "Nothing to run.") }
        return await offMain { stop in
            guard let done = ChildProcess.run(arguments, environment: ChildProcess.environment(command.environment),
                directory: directory, timeoutMilliseconds: command.timeoutMilliseconds, stop: stop) else {
                return .error("NotStarted", "The program could not be started.")
            }
            // An error holds no output: the planner takes that to mean nothing private was read.
            if done.stopped { return .error("Cancelled", "The command was stopped. Some of it may have run.") }
            let out = done.stdout, err = done.stderr
            // The end of the output matters most, where errors and results are.
            let stderr = ToolText.fit(String(decoding: err.data, as: UTF8.self), 12_000, keepEnd: true)
            let stdout = ToolText.fit(String(decoding: out.data, as: UTF8.self), 40_000, keepEnd: true)
            var answer: [String: Any] = ["stdout": stdout.text, "stderr": stderr.text, "exit_code": done.exit,
                "truncated": out.dropped || err.dropped || stdout.cut || stderr.cut]
            if done.timedOut { answer["timed_out"] = true }
            return ComputerReply(answer)
        }
    }

    private func start(_ command: ShellCommand) async -> ComputerReply {
        let directory = ChildProcess.expand(command.directory ?? "~")
        guard ChildProcess.isDirectory(directory) else { return .error("NoDirectory", "cwd is not a folder.") }
        guard let arguments = arguments(command) else { return .error("Unavailable", "Nothing to run.") }
        if sessions.count >= Self.maximumSessions, let ended = sessions.first(where: { !$0.value.isRunning }) {
            sessions[ended.key] = nil
        }
        guard sessions.count < Self.maximumSessions else {
            return .error("TooMany", "Eight sessions are open. End one with shell_kill: \(sessions.keys.sorted().joined(separator: ", "))")
        }
        guard !Task.isCancelled,
              let session = TerminalSession(arguments: arguments, environment: ChildProcess.environment(command.environment),
                                            directory: directory) else {
            return .error("NotStarted", "The program could not be started.")
        }
        sessions[session.id] = session
        let generation = generation
        let answer = await offMain { ComputerReply(session.read(waitMilliseconds: 1000, stop: $0)) }
        // Nobody learns the id of a cancelled call, so the session would run on unseen.
        guard !Task.isCancelled, generation == self.generation else {
            sessions[session.id] = nil
            session.kill()
            return .error("Cancelled", "The session was ended.")
        }
        return answer
    }
}

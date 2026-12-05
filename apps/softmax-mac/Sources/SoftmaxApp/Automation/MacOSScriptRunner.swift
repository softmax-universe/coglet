import CogletTypes
import CryptoKit
import Darwin
import Foundation
import SoftmaxRuntime

@MainActor
final class MacOSAutomationAllowlist {
    static let shared = MacOSAutomationAllowlist()

    var stepEnabled: Bool {
        get { defaults.bool(forKey: "macos.supervisedDrive") }
        set { defaults.set(newValue, forKey: "macos.supervisedDrive") }
    }

    var shortcuts: [String] { defaults.stringArray(forKey: "macos.allowedShortcuts") ?? [] }
    var templateEnabled: Bool {
        get { defaults.boolean(forKey: "macos.allowFinderWindowCount") }
        set { defaults.set(newValue, forKey: "macos.allowFinderWindowCount") }
    }

    private let defaults: UserDefaults
    init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    static func validShortcutName(_ name: String) -> Bool {
        (1...256).contains(name.utf8.count) && !name.hasPrefix("-")
            && !name.unicodeScalars.contains { CharacterSet.controlCharacters.contains($0) }
    }

    func permits(_ name: String) -> Bool {
        Self.validShortcutName(name) && shortcuts.contains { $0.utf8.elementsEqual(name.utf8) }
    }

    func allow(_ name: String) {
        guard Self.validShortcutName(name), !permits(name), shortcuts.count < 64 else { return }
        defaults.set(shortcuts + [name], forKey: "macos.allowedShortcuts")
    }

    func remove(_ name: String) {
        defaults.set(shortcuts.filter { !$0.utf8.elementsEqual(name.utf8) }, forKey: "macos.allowedShortcuts")
    }
}

struct MacOSScriptCommand: Sendable {
    let executable: String
    let arguments: [String]
    // A private file whose path replaces the corresponding argument.
    let input: Data?
    let inputIndex: Int?
}

struct MacOSScriptResult: Sendable {
    let status: UInt64
    let output: String
    let truncated: Bool

    var wire: CBORValue {
        .map([.init(key: "exit_status", value: .unsigned(status)),
              .init(key: "output", value: .text(output)),
              .init(key: "truncated", value: .boolean(truncated))])
    }
}

@MainActor
struct MacOSScriptRunner {
    struct Template {
        let id: String
        let bundleID: String
        let source: String
        let sha256: String

        var hasReviewedDigest: Bool {
            SHA256.hash(data: Data(source.utf8)).map { String(format: "%02x", $0) }.joined() == sha256
        }
    }

    // Reviewed effect: count Finder windows with the given name. The target and
    // program are literals. argv is compared as text and never evaluated.
    static let finderWindowCount = Template(id: "finder.count_named_windows.v1", bundleID: "com.apple.finder", source: """
        on run argv
            if (count of argv) is not 1 then error "Expected one window name"
            set requestedTitle to item 1 of argv
            tell application id "com.apple.finder"
                return count (Finder windows whose name is requestedTitle)
            end tell
        end run
        """, sha256: "97a9750d0c868a6d9ccde82c379b8b8d65f35a9e699d31aba27253dd984186c3")

    let targets: MacOSTargetValidator
    let allowlist: MacOSAutomationAllowlist
    let template: Template
    let execute: @Sendable (MacOSScriptCommand, @escaping @Sendable () -> Bool) async throws -> MacOSScriptResult

    init(targets: MacOSTargetValidator, allowlist: MacOSAutomationAllowlist = .shared,
         template: Template = Self.finderWindowCount,
         execute: @escaping @Sendable (MacOSScriptCommand, @escaping @Sendable () -> Bool) async throws -> MacOSScriptResult = MacOSBoundedProcess.run) {
        self.targets = targets
        self.allowlist = allowlist
        self.template = template
        self.execute = execute
    }

    func run(_ wire: CBORValue, authorized: @escaping @Sendable () -> Bool) async throws -> CBORValue {
        try validateMacOSWire(wire, rule: "macos-script")
        let args: [String]
        if case .array(let items)? = wire["args"] {
            args = items.compactMap { if case .text(let text) = $0 { return text }; return nil }
        } else { args = [] }
        guard args.allSatisfy({ !$0.utf8.contains(0) }) else { throw ExtensionSurfaceFailure.invalidArguments }
        let command: MacOSScriptCommand
        switch wire["kind"] {
        case .text("applescript"):
            guard wire["template_id"] == .text(template.id), wire["target_bundle_id"] == .text(template.bundleID),
                  allowlist.templateEnabled, template.hasReviewedDigest else { throw ExtensionSurfaceFailure.permissionDenied }
            _ = try targets.target(template.bundleID)
            command = MacOSScriptCommand(executable: "/usr/bin/osascript", arguments: [""] + args,
                                         input: Data(template.source.utf8), inputIndex: 0)
        case .text("shortcut"):
            guard case .text(let name)? = wire["shortcut_name"], allowlist.permits(name) else {
                throw ExtensionSurfaceFailure.permissionDenied
            }
            // Shortcuts declares no PID target. The person chooses a trusted local
            // workflow by exact name. Its optional input is a JSON array file.
            let input = args.isEmpty ? nil : try JSONEncoder().encode(args)
            let arguments = input == nil ? ["run", name] : ["run", name, "--input-path", ""]
            command = MacOSScriptCommand(executable: "/usr/bin/shortcuts", arguments: arguments,
                                         input: input, inputIndex: input == nil ? nil : 3)
        default:
            throw ExtensionSurfaceFailure.invalidArguments
        }
        guard !Task.isCancelled, authorized() else { throw ExtensionSurfaceFailure.cancelled }
        return try await execute(command, authorized).wire
    }
}

func validateMacOSWire(_ value: CBORValue, rule: String) throws {
    do { _ = try CBORCodec.encode(rule: rule, value: value) }
    catch { throw ExtensionSurfaceFailure.invalidArguments }
}

enum MacOSBoundedProcess {
    private final class Cancellation: @unchecked Sendable {
        private let lock = NSLock()
        private var stopped = false
        func cancel() { lock.withLock { stopped = true } }
        var cancelled: Bool { lock.withLock { stopped } }
    }

    static func run(_ command: MacOSScriptCommand, authorized: @escaping @Sendable () -> Bool) async throws -> MacOSScriptResult {
        try await run(command, timeout: .seconds(30), authorized: authorized)
    }

    static func run(_ command: MacOSScriptCommand, timeout: Duration,
                    authorized: @escaping @Sendable () -> Bool) async throws -> MacOSScriptResult {
        let cancellation = Cancellation()
        let deadline = ContinuousClock.now.advanced(by: timeout)
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    continuation.resume(with: Result {
                        try runBlocking(command, deadline: deadline) { !cancellation.cancelled && authorized() }
                    })
                }
            }
        } onCancel: { cancellation.cancel() }
    }

    private static func runBlocking(_ command: MacOSScriptCommand, deadline: ContinuousClock.Instant,
                                    authorized: () -> Bool) throws -> MacOSScriptResult {
        let fm = FileManager.default
        var arguments = command.arguments
        var temp: URL?
        defer { if let temp { try? fm.removeItem(at: temp) } }
        if let input = command.input, let index = command.inputIndex {
            let directory = fm.temporaryDirectory.appendingPathComponent("softmax-automation-\(UUID().uuidString)")
            try fm.createDirectory(at: directory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
            temp = directory
            let file = directory.appendingPathComponent(command.executable == "/usr/bin/osascript" ? "template.applescript" : "input.json")
            try input.write(to: file, options: .withoutOverwriting)
            arguments[index] = file.path
        }
        let pipe = Pipe()
        let readEnd = pipe.fileHandleForReading
        let writeEnd = pipe.fileHandleForWriting
        let readFD = readEnd.fileDescriptor
        let writeFD = writeEnd.fileDescriptor
        defer { try? readEnd.close(); try? writeEnd.close() }
        guard readFD > STDERR_FILENO, writeFD > STDERR_FILENO,
              fcntl(readFD, F_SETFL, O_NONBLOCK) != -1,
              fcntl(readFD, F_SETFD, FD_CLOEXEC) != -1, fcntl(writeFD, F_SETFD, FD_CLOEXEC) != -1 else {
            throw ExtensionSurfaceFailure.unavailable
        }
        guard ContinuousClock.now < deadline else { throw ExtensionSurfaceFailure.deadlineExceeded }
        guard authorized() else { throw ExtensionSurfaceFailure.cancelled }
        let pid = try spawn(command.executable, arguments: arguments, output: writeFD)
        try? writeEnd.close()

        var status: Int32 = 0
        var reaped = false
        defer {
            if !reaped {
                // Kill only our unreaped child/process group. Reaping off the
                // caller's path keeps a wedged kernel wait outside the deadline.
                Darwin.kill(-pid, SIGKILL)
                Darwin.kill(pid, SIGKILL)
                DispatchQueue.global(qos: .utility).async {
                    var discarded: Int32 = 0
                    while waitpid(pid, &discarded, 0) < 0 && errno == EINTR {}
                }
            }
        }
        var buffer = [UInt8](repeating: 0, count: 8192)
        var output = Data()
        var truncated = false
        var eof = false
        let limit = 65_536
        func drain() throws {
            // Bound each turn so a continuously writing child never starves
            // cancellation, waitpid, or the monotonic deadline.
            for _ in 0..<16 where !eof {
                let count = buffer.withUnsafeMutableBytes { Darwin.read(readFD, $0.baseAddress, $0.count) }
                if count == 0 { eof = true; return }
                if count < 0 {
                    guard errno == EINTR || errno == EAGAIN else { throw ExtensionSurfaceFailure.unavailable }
                    return
                }
                let copied = min(count, limit - output.count)
                output.append(contentsOf: buffer.prefix(copied))
                truncated = truncated || copied < count
            }
        }
        while true {
            guard ContinuousClock.now < deadline else { throw ExtensionSurfaceFailure.deadlineExceeded }
            guard authorized() else { throw ExtensionSurfaceFailure.cancelled }
            try drain()
            let done = waitpid(pid, &status, WNOHANG)
            if done == pid {
                reaped = true
                try drain()
                truncated = truncated || !eof
                break
            }
            if done < 0 && errno != EINTR {
                if errno == ECHILD { reaped = true }
                throw ExtensionSurfaceFailure.unavailable
            }
            if eof { usleep(10_000) }
            else {
                var fd = pollfd(fd: readFD, events: Int16(POLLIN), revents: 0)
                _ = Darwin.poll(&fd, 1, 10)
            }
        }
        // Replacement characters for malformed UTF-8 can expand byte count.
        let decoded = String(decoding: output, as: UTF8.self)
        var bounded = String.UnicodeScalarView()
        var remaining = limit
        for scalar in decoded.unicodeScalars {
            let width = scalar.utf8.count
            guard remaining >= width else { truncated = true; break }
            remaining -= width
            bounded.append(scalar)
        }
        let signal = status & 0x7f
        let exitStatus = signal == 0 ? (status >> 8) & 0xff : min(255, 128 + signal)
        return MacOSScriptResult(status: UInt64(exitStatus), output: String(bounded), truncated: truncated)
    }

    private static func spawn(_ path: String, arguments: [String], output: Int32) throws -> pid_t {
        var actions: posix_spawn_file_actions_t?
        var attributes: posix_spawnattr_t?
        guard posix_spawn_file_actions_init(&actions) == 0 else { throw ExtensionSurfaceFailure.unavailable }
        defer { posix_spawn_file_actions_destroy(&actions) }
        guard posix_spawnattr_init(&attributes) == 0 else { throw ExtensionSurfaceFailure.unavailable }
        defer { posix_spawnattr_destroy(&attributes) }
        var noSignals = sigset_t()
        sigemptyset(&noSignals)
        let flags = Int16(POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_SETSIGMASK)
        guard posix_spawnattr_setflags(&attributes, flags) == 0,
              posix_spawnattr_setpgroup(&attributes, 0) == 0,
              posix_spawnattr_setsigmask(&attributes, &noSignals) == 0,
              posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0) == 0,
              posix_spawn_file_actions_adddup2(&actions, output, STDOUT_FILENO) == 0,
              posix_spawn_file_actions_adddup2(&actions, output, STDERR_FILENO) == 0 else {
            throw ExtensionSurfaceFailure.unavailable
        }
        var argv = ([path] + arguments).map { strdup($0) }
        var env = ["PATH=/usr/bin:/bin", "HOME=\(NSHomeDirectory())", "LANG=en_US.UTF-8"].map { strdup($0) }
        defer { argv.forEach { free($0) }; env.forEach { free($0) } }
        guard argv.allSatisfy({ $0 != nil }), env.allSatisfy({ $0 != nil }) else { throw ExtensionSurfaceFailure.exhausted }
        argv.append(nil)
        env.append(nil)
        var pid: pid_t = 0
        guard posix_spawn(&pid, path, &actions, &attributes, &argv, &env) == 0, pid > 0 else {
            throw ExtensionSurfaceFailure.unavailable
        }
        return pid
    }
}

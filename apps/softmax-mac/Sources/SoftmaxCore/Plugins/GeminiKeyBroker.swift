import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Reads the Gemini key from the host's broker into memory only, once per request.
public struct GeminiKeyBroker: Sendable {
    // Same binding as coglet-llm's broker_secrets::GEMINI_SCOPE (including image generation).
    static let scope = "user/coglet-gemini-api-key"
    let executable: String
    let environment: [String: String]
    let timeout: TimeInterval

    public init(executable: String, environment: [String: String], timeout: TimeInterval = 10) {
        self.executable = executable; self.environment = environment; self.timeout = timeout
    }

    public static func executable(environment: [String: String], home: URL,
                                  isExecutable: (String) -> Bool = FileManager.default.isExecutableFile(atPath:)) -> String? {
        var candidates: [String] = []
        if let override = environment["TOKEN_BROKER_BIN"], !override.isEmpty { candidates.append(override) }
        candidates += [home.appendingPathComponent(".local/bin/token-broker").path,
                       "/opt/homebrew/bin/token-broker", "/usr/local/bin/token-broker"]
        return candidates.first(where: isExecutable)
    }

    public func key() async -> String? {
        // Detached work is itself bounded, even if its caller leaves while the broker is being asked.
        await Task.detached { self.fetch() }.value
    }

    private func fetch() -> String? {
        let output = Pipe()
        defer {
            try? output.fileHandleForReading.close()
            try? output.fileHandleForWriting.close()
        }
        // Establish the group atomically at spawn, before the broker can fork. A
        // post-launch setpgid races exec; killing only the leader leaks held children.
        #if canImport(Darwin)
        var actions: posix_spawn_file_actions_t?
        var attributes: posix_spawnattr_t?
        #else
        var actions = posix_spawn_file_actions_t()
        var attributes = posix_spawnattr_t()
        #endif
        guard posix_spawn_file_actions_init(&actions) == 0 else { return nil }
        defer { posix_spawn_file_actions_destroy(&actions) }
        guard posix_spawnattr_init(&attributes) == 0 else { return nil }
        defer { posix_spawnattr_destroy(&attributes) }
        let fd = output.fileHandleForReading.fileDescriptor
        guard posix_spawnattr_setflags(&attributes, Int16(POSIX_SPAWN_SETPGROUP)) == 0,
              posix_spawnattr_setpgroup(&attributes, 0) == 0,
              posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0) == 0,
              posix_spawn_file_actions_addopen(&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0) == 0,
              posix_spawn_file_actions_adddup2(&actions, output.fileHandleForWriting.fileDescriptor, STDOUT_FILENO) == 0,
              posix_spawn_file_actions_addclose(&actions, fd) == 0,
              posix_spawn_file_actions_addclose(&actions, output.fileHandleForWriting.fileDescriptor) == 0 else { return nil }
        let arguments = [executable, "exec", "--scope", Self.scope, "--reason", "Softmax media generation", "--",
                         "/bin/sh", "-c", "printf %s \"$GEMINI_API_KEY\""]
        let argv = arguments.map { strdup($0) } + [nil]
        let envp = environment.map { strdup("\($0.key)=\($0.value)") } + [nil]
        defer { for pointer in argv + envp { free(pointer) } }
        var pid: pid_t = 0
        let spawned = argv.withUnsafeBufferPointer { argv in
            envp.withUnsafeBufferPointer { envp in
                posix_spawn(&pid, executable, &actions, &attributes, argv.baseAddress!, envp.baseAddress!)
            }
        }
        guard spawned == 0 else { return nil }
        var reaped = false
        defer {
            // Also terminate children holding stdout when the broker has exited.
            kill(-pid, SIGKILL)
            if !reaped {
                var status: Int32 = 0
                while waitpid(pid, &status, 0) == -1 && errno == EINTR {}
            }
        }
        try? output.fileHandleForWriting.close()
        guard fcntl(fd, F_SETFL, O_NONBLOCK) != -1 else { return nil }
        let deadline = ProcessInfo.processInfo.systemUptime + min(10, max(0.01, timeout))
        var data = Data(), eof = false
        while ProcessInfo.processInfo.systemUptime < deadline {
            var buffer = [UInt8](repeating: 0, count: 513)
            let count = read(fd, &buffer, buffer.count)
            if count > 0 {
                data.append(contentsOf: buffer.prefix(count))
                guard data.count <= 512 else { return nil }
            } else if count == 0 { eof = true }
            else if errno != EAGAIN && errno != EINTR { return nil }
            if eof {
                var status: Int32 = 0
                let result = waitpid(pid, &status, WNOHANG)
                if result == pid {
                    reaped = true
                    guard status == 0 else { return nil }
                    return Self.key(from: data)
                }
                if result == -1 && errno != EINTR { return nil }
            }
            Thread.sleep(forTimeInterval: 0.01)
        }
        return nil
    }

    static func key(from data: Data) -> String? {
        guard (1...512).contains(data.count), data.allSatisfy({ (0x21...0x7E).contains($0) }) else { return nil }
        return String(decoding: data, as: UTF8.self)
    }
}

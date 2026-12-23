import Foundation

/// Runs the user's installed `claude` with their own sign-in. Input and output go through private
/// temporary files, so a large reply or a helper that outlives Claude Code cannot block the app.
@MainActor public final class ClaudeCodeCLI: ClaudeCodeRunning {
    public enum Failure: Error { case notInstalled, folderMissing }
    static let maxOutputBytes = 8 * 1024 * 1024
    static let maxErrorBytes = 1024
    static let killDelay: TimeInterval = 5

    private let candidates: [String]
    private let environment: [String: String]

    public init(candidates: [String]? = nil, environment: [String: String] = ProcessInfo.processInfo.environment) {
        let home = NSHomeDirectory()
        self.candidates = candidates ?? ["\(home)/.local/bin/claude", "\(home)/.claude/local/claude",
                                         "/opt/homebrew/bin/claude", "/usr/local/bin/claude"]
        self.environment = environment
    }

    private var executable: String? { candidates.first { FileManager.default.isExecutableFile(atPath: $0) } }
    public var isAvailable: Bool { executable != nil }

    /// Only what Claude Code needs, so the app's own keys never reach it or its tools. Apps opened
    /// from Finder have a bare PATH, so the usual install locations are added.
    static func childEnvironment(_ source: [String: String], executable: String) -> [String: String] {
        let keep: Set<String> = ["HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "LC_ALL", "SSH_AUTH_SOCK",
                                 "CLAUDE_CONFIG_DIR", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY", "NODE_EXTRA_CA_CERTS"]
        var out = source.filter { keep.contains($0.key) || $0.key.hasPrefix("ANTHROPIC_") }
        let home = out["HOME"] ?? NSHomeDirectory()
        var path = [(executable as NSString).deletingLastPathComponent, "\(home)/.local/bin", "/opt/homebrew/bin", "/usr/local/bin"]
        path += (source["PATH"] ?? "").split(separator: ":").map(String.init) + ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
        var seen: Set<String> = []
        out["PATH"] = path.filter { seen.insert($0).inserted }.joined(separator: ":")
        return out
    }

    public func start(_ invocation: ClaudeCodeInvocation,
                      onExit: @escaping @MainActor (ClaudeCodeExit) -> Void) throws -> any ClaudeCodeProcess {
        guard let executable else { throw Failure.notInstalled }
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: invocation.folderPath, isDirectory: &isDirectory),
              isDirectory.boolValue else { throw Failure.folderMissing }

        let scratch = FileManager.default.temporaryDirectory.appendingPathComponent("softmax-claude-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: false,
                                                attributes: [.posixPermissions: 0o700])
        let input = scratch.appendingPathComponent("in"), output = scratch.appendingPathComponent("out")
        let errors = scratch.appendingPathComponent("err")
        let process = Process()
        do {
            try Data(invocation.text.utf8).write(to: input)
            try Data().write(to: output); try Data().write(to: errors)
            process.executableURL = URL(fileURLWithPath: executable)
            process.arguments = invocation.arguments
            process.currentDirectoryURL = URL(fileURLWithPath: invocation.folderPath, isDirectory: true)
            process.environment = Self.childEnvironment(environment, executable: executable)
            process.standardInput = try FileHandle(forReadingFrom: input)
            process.standardOutput = try FileHandle(forWritingTo: output)
            process.standardError = try FileHandle(forWritingTo: errors)
            process.terminationHandler = { ended in
                let exit = ClaudeCodeExit(status: ended.terminationReason == .exit ? ended.terminationStatus : -1,
                    output: Self.read(output, limit: Self.maxOutputBytes),
                    errorOutput: String(decoding: Self.read(errors, limit: Self.maxErrorBytes), as: UTF8.self))
                try? FileManager.default.removeItem(at: scratch)
                Task { @MainActor in onExit(exit) }
            }
            try process.run()
        } catch {
            try? FileManager.default.removeItem(at: scratch)
            throw error
        }
        return Running(process)
    }

    /// Output past `limit` is cut, so an oversized reply fails to parse and reports as failed.
    nonisolated private static func read(_ url: URL, limit: Int) -> Data {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return Data() }
        defer { try? handle.close() }
        return (try? handle.read(upToCount: limit)) ?? Data()
    }

    @MainActor private final class Running: ClaudeCodeProcess {
        private let process: Process
        init(_ process: Process) { self.process = process }

        /// Asks Claude Code to stop, so it can end its own helpers, then insists.
        func terminate() {
            guard process.isRunning else { return }
            process.terminate()
            let process = process
            Task { @MainActor in
                try? await Task.sleep(for: .seconds(ClaudeCodeCLI.killDelay))
                if process.isRunning { kill(process.processIdentifier, SIGKILL) }
            }
        }
    }
}

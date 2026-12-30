import Foundation

/// Asks the host's `token-broker` for the Gemini key, once for each request. The key is only held in
/// memory: never in arguments, files, settings or logs.
public struct GeminiKeyBroker: Sendable {
    /// The scope that Gemini Live already uses on this Mac.
    static let scope = "gemini.inference"

    let executable: String
    let environment: [String: String]
    let timeout: TimeInterval

    public init(executable: String, environment: [String: String], timeout: TimeInterval = 10) {
        self.executable = executable; self.environment = environment; self.timeout = timeout
    }

    /// The same places as for the bundled hub.
    public static func executable(environment: [String: String], home: URL,
                                  isExecutable: (String) -> Bool = FileManager.default.isExecutableFile(atPath:)) -> String? {
        var candidates: [String] = []
        if let override = environment["TOKEN_BROKER_BIN"], !override.isEmpty { candidates.append(override) }
        candidates += [home.appendingPathComponent(".local/bin/token-broker").path,
                       "/opt/homebrew/bin/token-broker", "/usr/local/bin/token-broker"]
        return candidates.first(where: isExecutable)
    }

    public func key() async -> String? {
        await Task.detached { self.fetch() }.value
    }

    private func fetch() -> String? {
        let process = Process(), output = Pipe()
        process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = ["exec", "--scope", Self.scope, "--reason", "Softmax media generation", "--",
                             "/bin/sh", "-c", "printf %s \"$GEMINI_API_KEY\""]
        process.environment = environment
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        do { try process.run() } catch { return nil }
        let deadline = Date().addingTimeInterval(timeout)
        while process.isRunning {
            guard Date() < deadline else { process.terminate(); return nil }
            Thread.sleep(forTimeInterval: 0.02)
        }
        guard process.terminationStatus == 0 else { return nil }
        // A key is far smaller than the pipe's buffer, and one read doesn't wait for a helper left behind.
        return Self.key(from: output.fileHandleForReading.availableData)
    }

    static func key(from data: Data) -> String? {
        guard (1...512).contains(data.count), data.allSatisfy({ (0x21...0x7E).contains($0) }) else { return nil }
        return String(decoding: data, as: UTF8.self)
    }
}

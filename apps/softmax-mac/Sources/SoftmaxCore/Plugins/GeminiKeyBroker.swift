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
        let process = Process(), output = Pipe()
        process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = ["exec", "--scope", Self.scope, "--reason", "Softmax media generation", "--",
                             "/bin/sh", "-c", "printf %s \"$GEMINI_API_KEY\""]
        process.environment = environment
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        defer {
            try? output.fileHandleForReading.close()
            try? output.fileHandleForWriting.close()
            if process.isRunning { kill(process.processIdentifier, SIGKILL) }
        }
        do { try process.run() } catch { return nil }
        try? output.fileHandleForWriting.close()
        let fd = output.fileHandleForReading.fileDescriptor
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
            if !process.isRunning {
                guard process.terminationStatus == 0 else { return nil }
                if eof { return Self.key(from: data) }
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

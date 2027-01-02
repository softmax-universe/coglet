import Foundation

/// Apple's `shortcuts` and `mdfind` tools, without a shell, bounded in time and output.
@MainActor enum MacCommands {
    nonisolated static func run(_ tool: String, _ arguments: [String], seconds: Double = 20) async -> String? {
        await Task.detached { () -> String? in
            let process = Process(), pipe = Pipe()
            process.executableURL = URL(fileURLWithPath: tool)
            process.arguments = arguments
            process.standardOutput = pipe
            process.standardError = FileHandle.nullDevice
            process.standardInput = FileHandle.nullDevice
            do { try process.run() } catch { return nil }
            nonisolated(unsafe) let child = process
            let limit = DispatchWorkItem { child.terminate() }
            DispatchQueue.global().asyncAfter(deadline: .now() + seconds, execute: limit)
            defer { limit.cancel() }
            var output = Data()
            while let chunk = try? pipe.fileHandleForReading.read(upToCount: 65_536), !chunk.isEmpty {
                if output.count < 262_144 { output.append(chunk) }
            }
            process.waitUntilExit()
            guard process.terminationStatus == 0 else { return nil }
            return String(decoding: output, as: UTF8.self)
        }.value
    }

    private static func names() async -> [String]? {
        await run("/usr/bin/shortcuts", ["list"]).map { $0.split(separator: "\n").map(String.init) }
    }

    static func listShortcuts() async -> [String: Any] {
        guard let names = await names() else { return ["error": "Unavailable"] }
        let allowed = MacOSAutomationAllowlist.shared
        return ["shortcuts": names.prefix(200).map { ["name": $0, "allowed": allowed.permits($0)] as [String: Any] }]
    }

    /// Only a Shortcut on the person's own list runs, as for `macos.step`.
    static func runShortcut(_ name: String, input: String?) async -> [String: Any] {
        guard MacOSAutomationAllowlist.shared.permits(name) else {
            return ["error": "NotAllowed", "note": "The person has to add this Shortcut to the allowed list in Softmax Settings first."]
        }
        var arguments = ["run", name, "--output-path", "-"]
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("softmax-\(UUID().uuidString).txt")
        defer { try? FileManager.default.removeItem(at: file) }
        if let input {
            guard FileManager.default.createFile(atPath: file.path, contents: Data(input.utf8),
                                                 attributes: [.posixPermissions: 0o600]) else { return ["error": "Unavailable"] }
            arguments += ["--input-path", file.path]
        }
        guard let output = await run("/usr/bin/shortcuts", arguments, seconds: 30) else {
            return ["error": "Failed", "note": "The Shortcut failed or took longer than 30 seconds."]
        }
        return ["ran": name, "output": String(output.prefix(4096))]
    }

    static func spotlight(_ query: String) async -> [String: Any] {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        guard let output = await run("/usr/bin/mdfind", ["-onlyin", home, query]) else { return ["error": "Unavailable"] }
        // The Library holds other apps' private data.
        let paths = output.split(separator: "\n").map(String.init).filter { !$0.hasPrefix(home + "/Library/") }
        return ["paths": Array(paths.prefix(50)), "more": paths.count > 50]
    }
}

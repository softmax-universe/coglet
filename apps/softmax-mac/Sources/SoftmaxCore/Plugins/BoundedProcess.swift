import Foundation

/// Runs one program without a shell, bounded in time and output. Cancelling the caller kills it,
/// also when that happens while it starts.
public enum BoundedProcess {
    /// Its output, or nil when it did not start, failed, ran too long or was cancelled.
    public static func run(_ tool: String, _ arguments: [String], seconds: Double = 20) async -> String? {
        let child = Child()
        return await withTaskCancellationHandler {
            if Task.isCancelled { child.stop() }
            let output = await Task.detached { () -> String? in
                let process = Process(), pipe = Pipe()
                process.executableURL = URL(fileURLWithPath: tool)
                process.arguments = arguments
                process.standardOutput = pipe
                process.standardError = FileHandle.nullDevice
                process.standardInput = FileHandle.nullDevice
                guard child.start(process) else { return nil }
                let limit = DispatchWorkItem { child.stop() }
                DispatchQueue.global().asyncAfter(deadline: .now() + seconds, execute: limit)
                defer { limit.cancel() }
                var output = Data()
                while let chunk = try? pipe.fileHandleForReading.read(upToCount: 65_536), !chunk.isEmpty {
                    if output.count < 262_144 { output.append(chunk) }
                }
                process.waitUntilExit()
                guard !child.killed, process.terminationStatus == 0 else { return nil }
                return String(decoding: output, as: UTF8.self)
            }.value
            return Task.isCancelled ? nil : output
        } onCancel: { child.stop() }
    }

    private final class Child: @unchecked Sendable {
        private let lock = NSLock()
        private var process: Process?
        private var stopped = false

        var killed: Bool { lock.withLock { stopped } }

        /// False when it was cancelled first, or did not start.
        func start(_ process: Process) -> Bool {
            lock.withLock {
                guard !stopped else { return false }
                do { try process.run() } catch { return false }
                self.process = process
                return true
            }
        }

        /// SIGKILL, which a program cannot ignore.
        func stop() {
            lock.withLock {
                stopped = true
                if let process, process.isRunning { _ = kill(process.processIdentifier, SIGKILL) }
            }
        }
    }
}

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
                let output = drain(pipe.fileHandleForReading.fileDescriptor, of: process, child)
                process.waitUntilExit()
                guard !child.killed, process.terminationStatus == 0 else { return nil }
                return String(decoding: output, as: UTF8.self)
            }.value
            return Task.isCancelled ? nil : output
        } onCancel: { child.stop() }
    }

    /// Not up to the end of the pipe: programs that the child started may hold it open for long.
    private static func drain(_ descriptor: Int32, of process: Process, _ child: Child) -> Data {
        var output = Data(), buffer = [UInt8](repeating: 0, count: 65_536)
        while !child.killed {
            // Asked before the poll: what the child wrote before it ended is then there to read.
            let running = process.isRunning
            var ready = pollfd(fd: descriptor, events: Int16(POLLIN), revents: 0)
            if poll(&ready, 1, 20) > 0 {
                let count = read(descriptor, &buffer, buffer.count)
                if count <= 0 { break }
                if output.count < 262_144 { output.append(contentsOf: buffer[0..<count]) }
            } else if !running {
                break
            }
        }
        return output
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

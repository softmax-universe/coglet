import Foundation

/// Runs potentially blocking folder-access probes off the main actor. Cancellation returns
/// without waiting for a held OS call, and prevents the worker from probing another folder.
public enum FileFolderAccess {
    public static func closed(
        _ folders: [URL], probe: @escaping @Sendable (URL) -> Bool
    ) async throws -> [String] {
        let (results, done) = AsyncStream.makeStream(of: [String].self, bufferingPolicy: .bufferingOldest(1))
        let worker = Task.detached(priority: .userInitiated) {
            defer { done.finish() }
            var closed: [String] = []
            for folder in folders {
                guard !Task.isCancelled else { return }
                if probe(folder) { closed.append(folder.lastPathComponent) }
            }
            done.yield(closed)
        }
        return try await withTaskCancellationHandler {
            defer { worker.cancel(); done.finish() }
            for await closed in results {
                try Task.checkCancellation()
                return closed
            }
            throw CancellationError()
        } onCancel: {
            worker.cancel()
            done.finish()
        }
    }
}

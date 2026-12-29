import Darwin
import Foundation
import SoftmaxCore

/// Asks Spotlight for files by name. It reads names and dates, never contents.
@MainActor final class SpotlightFileSearch: FileSearching {
    func search(name: String, folders: [URL]) async throws -> FileSearchHits {
        let closed = await Self.closed(folders)
        try Task.checkCancellation()
        let open = folders.filter { !closed.contains($0.lastPathComponent) }
        guard !open.isEmpty else { return FileSearchHits(paths: [], closed: closed) }
        return FileSearchHits(paths: try await SpotlightQuery().run(name: name, folders: open), closed: closed)
    }

    /// Spotlight leaves out what an app may not see, without saying so. Opening each folder first
    /// makes macOS ask where it has not yet, and tells a refusal apart from nothing found.
    /// It stays off the main thread, because it waits while macOS asks.
    private nonisolated static func closed(_ folders: [URL]) async -> [String] {
        await Task.detached(priority: .userInitiated) {
            folders.compactMap { folder -> String? in
                if let handle = opendir(folder.path) {
                    closedir(handle)
                    return nil
                }
                return errno == EPERM || errno == EACCES ? folder.lastPathComponent : nil
            }
        }.value
    }
}

/// One gathering pass of an `NSMetadataQuery`, stopped as soon as it is done or cancelled.
@MainActor private final class SpotlightQuery {
    private struct Unavailable: Error {}
    private let query = NSMetadataQuery()
    private var observer: NSObjectProtocol?
    private var waiting: CheckedContinuation<[String], Error>?

    func run(name: String, folders: [URL]) async throws -> [String] {
        query.predicate = NSPredicate(format: "%K CONTAINS[cd] %@", NSMetadataItemFSNameKey, name)
        query.searchScopes = folders
        query.sortDescriptors = [NSSortDescriptor(key: NSMetadataItemFSContentChangeDateKey, ascending: false)]
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                waiting = continuation
                observer = NotificationCenter.default.addObserver(
                    forName: .NSMetadataQueryDidFinishGathering, object: query, queue: .main
                ) { [weak self] _ in
                    MainActor.assumeIsolated { self?.finish(failed: false) }
                }
                if Task.isCancelled || !query.start() { finish(failed: true) }
            }
        } onCancel: {
            Task { @MainActor in self.finish(failed: true) }
        }
    }

    private func finish(failed: Bool) {
        guard let waiting else { return }
        self.waiting = nil
        if let observer { NotificationCenter.default.removeObserver(observer) }
        observer = nil
        query.disableUpdates()
        let paths = (0..<(failed ? 0 : min(query.resultCount, 1000))).compactMap {
            (query.result(at: $0) as? NSMetadataItem)?.value(forAttribute: NSMetadataItemPathKey) as? String
        }
        query.stop()
        if failed { waiting.resume(throwing: Unavailable()) } else { waiting.resume(returning: paths) }
    }
}

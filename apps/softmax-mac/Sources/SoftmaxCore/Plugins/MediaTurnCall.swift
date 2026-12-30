import Foundation

/// The computer route owns a media call only while its turn and reply deadline are live.
/// The final synchronous check also fences transports/decoders that ignore cancellation.
@MainActor public enum MediaTurnCall {
    @TaskLocal public static var isActive: @MainActor @Sendable () -> Bool = { true }

    public static func run<T: Sendable>(turn: String?, deadline: Date?,
        currentTurn: @escaping @MainActor @Sendable () -> String?,
        operation: @escaping @MainActor @Sendable () async -> T
    ) async -> T? {
        guard let turn, let deadline, deadline.timeIntervalSinceNow > 0,
              deadline.timeIntervalSinceNow <= 200, currentTurn() == turn,
              !Task.isCancelled else { return nil }
        let eligible: @MainActor @Sendable () -> Bool = {
            currentTurn() == turn && Date() < deadline
        }
        let work = Task { @MainActor in
            await $isActive.withValue(eligible) { await operation() }
        }
        let watcher = Task { @MainActor in
            while !Task.isCancelled {
                guard eligible() else { work.cancel(); return }
                do { try await Task.sleep(for: .milliseconds(20)) } catch { return }
            }
        }
        defer { watcher.cancel() }
        let result = await withTaskCancellationHandler {
            await work.value
        } onCancel: { work.cancel() }
        guard eligible(), !Task.isCancelled else { return nil }
        return result
    }
}

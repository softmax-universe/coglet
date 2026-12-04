import Foundation

/// Serializes native browser task begin/effect/end across mailbox incarnations.
/// Submission is synchronous (unlike spawning independent actor Tasks): a cleanup
/// registered by a fence cannot be overtaken by a successor's begin. Kill must be
/// started OUTSIDE this lane so a pending consent card cannot delay revocation.
public final class BrowserSurfaceExecutionLane: @unchecked Sendable {
    private let lock = NSLock()
    private var tail: Task<Void, Never>?

    public init() {}

    @discardableResult
    public func submit(_ operation: @escaping @Sendable () async -> Void) -> Task<Void, Never> {
        lock.withLock {
            let previous = tail
            let next = Task.detached {
                await previous?.value
                // Even cancelled entries must run their bookkeeping/receipt
                // closure. The executor checks cancellation before any effect.
                await operation()
            }
            tail = next
            return next
        }
    }
}

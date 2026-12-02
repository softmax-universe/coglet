import Foundation

/// One irreversible, bounded AppKit termination attempt. Cancellation of logout
/// by another app leaves this process quiesced until relaunch, never re-admitted.
/// No reset is performed: crash, cleanup failure and timeout remain fail-closed.
@MainActor public final class RuntimeTerminationCoordinator {
    public enum Decision: Equatable, Sendable { case terminateNow, terminateLater }
    private enum State { case idle, pending, completed }
    private let host: RuntimeHost
    private let quiesce: () -> Void
    private let finish: () -> Void
    private let bound: Duration
    private var state = State.idle
    // Internal completion handle: the reply deadline is not a cleanup join.
    // Tests observe this existing task without issuing another stop or changing
    // the production timeout / best-effort cleanup behavior.
    private(set) var cleanupTask: Task<Void, Never>?

    /// The bound is cooperative (main-actor/native synchronous work cannot be preempted).
    /// `finish` replies exactly once for a deferred request, including cleanup failure.
    public init(host: RuntimeHost, bound: Duration = .seconds(5),
                quiesce: @escaping () -> Void, finish: @escaping () -> Void) {
        self.host = host; self.bound = bound; self.quiesce = quiesce; self.finish = finish
    }

    public func request() -> Decision {
        switch state {
        case .pending: return .terminateLater
        case .completed: return .terminateNow
        case .idle: break
        }
        // Latch before any synchronous callback, which may reenter request().
        state = .pending
        host.beginTermination(); quiesce()
        if host.state == .stopped && !host.isTransitioning {
            state = .completed
            return .terminateNow
        }
        // Do not cancel best-effort durable cleanup when the reply bound expires.
        let stop = Task { @MainActor [host] in await host.stopForTermination() }
        let timer = Task { @MainActor [weak self, bound] in
            do { try await Task.sleep(for: bound) } catch { return }
            self?.complete()
        }
        cleanupTask = Task { @MainActor [weak self] in
            await stop.value
            timer.cancel()
            self?.complete()
        }
        return .terminateLater
    }

    private func complete() {
        guard state == .pending else { return }
        state = .completed
        host.finishTermination()
        finish()
    }
}

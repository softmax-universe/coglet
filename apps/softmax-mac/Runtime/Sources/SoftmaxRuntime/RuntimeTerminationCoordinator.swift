import Foundation

/// Ordinary OS/AppKit termination (logout, restart, Apple-Event quit, installer
/// quit) must close the local runtime and its durable surface session exactly
/// as the in-app Quit does. Without that, the next launch finds the ledger's
/// running marker and fails closed ("Unclean surface restart").
///
/// This never resets, deletes or recreates the surface/WAL: a crash or SIGKILL
/// still leaves the marker and still fails closed. A failed or timed-out stop
/// never blocks termination (the OS will not wait indefinitely) and never
/// expands grants.
@MainActor public final class RuntimeTerminationCoordinator {
    public enum Decision: Equatable, Sendable { case terminateNow, terminateLater }
    private let host: RuntimeHost
    private let quiesce: () -> Void
    private let finish: () -> Void
    private let bound: Duration
    private var pending = false

    /// - quiesce: synchronous native input stop (runs before any await).
    /// - finish: replies to AppKit (`reply(toApplicationShouldTerminate: true)`); called exactly once per deferred request.
    public init(host: RuntimeHost, bound: Duration = .seconds(5),
                quiesce: @escaping () -> Void, finish: @escaping () -> Void) {
        self.host = host; self.bound = bound; self.quiesce = quiesce; self.finish = finish
    }

    public func request() -> Decision {
        RuntimeTerminationCoordinator.legacyDecision
    }
    // RED stub: legacy behavior, the runtime is never closed.
    private static let legacyDecision = Decision.terminateNow
}

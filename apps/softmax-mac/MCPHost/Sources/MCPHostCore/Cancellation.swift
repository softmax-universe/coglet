import Foundation

/// Revocable authority for one adapter generation.
///
/// A check-then-act on a boolean is not enough: `stop` can run between the check
/// and the concrete effect (process spawn, request write, URLSession resume).
/// Instead every effect boundary either
///   * runs under `admit`, which refuses when revoked and otherwise performs the
///     effect and registers its cancel hook inside ONE critical section that
///     `revoke()` also takes, or
///   * registers a cancel hook with `register` before touching a shared resource
///     and re-checks `isRevoked` under that resource's own lock.
/// `revoke()` flips the flag and then runs the hooks OUTSIDE the lock. Hooks must
/// be non-blocking (signal a process group, cancel a task); stop never waits on IO
/// or reaping.
public final class MCPCancellationToken: @unchecked Sendable {
    public final class Registration: @unchecked Sendable {
        fileprivate let id: UInt64
        fileprivate weak var owner: MCPCancellationToken?
        fileprivate init(id: UInt64, owner: MCPCancellationToken) { self.id = id; self.owner = owner }
        /// Drop the hook once the guarded operation finished.
        public func release() { owner?.remove(id) }
    }
    private let lock = NSLock()
    private var revoked = false
    private var nextID: UInt64 = 0
    private var hooks: [UInt64: @Sendable () -> Void] = [:]
    // Immutable, bounded time checks only: no token locks, IO or re-entry.
    let admissionCheck: @Sendable () throws -> Void

    public init(admissionCheck: @escaping @Sendable () throws -> Void = {}) { self.admissionCheck = admissionCheck }
    /// A token that is never revoked, for callers with no owning generation.
    public static let unrevocable = MCPCancellationToken()

    public var isRevoked: Bool {
        lock.lock(); defer { lock.unlock() }
        return revoked || (try? admissionCheck()) == nil
    }
    public func check() throws {
        lock.lock(); defer { lock.unlock() }
        guard !revoked else { throw MCPFailure("cancelled") }
        try admissionCheck()
    }

    /// Revoke exactly once; every registered hook runs once, outside the lock.
    public func revoke() {
        lock.lock()
        if revoked { lock.unlock(); return }
        revoked = true
        let pending = Array(hooks.values); hooks = [:]
        lock.unlock()
        pending.forEach { $0() }
    }

    /// Register a cancel hook; throws `cancelled` (and registers nothing) if revoked.
    public func register(_ cancel: @escaping @Sendable () -> Void) throws -> Registration {
        lock.lock(); defer { lock.unlock() }
        guard !revoked else { throw MCPFailure("cancelled") }
        try admissionCheck()
        nextID += 1; hooks[nextID] = cancel
        return Registration(id: nextID, owner: self)
    }

    /// Atomic admission: `effect` runs only if the token is live, and the cancel
    /// hook it returns is registered before `revoke()` can observe the token.
    /// `effect` must be short and non-blocking (spawn, resume): `revoke()` waits for it.
    public func admit<T>(_ effect: () throws -> (value: T, cancel: @Sendable () -> Void)) throws -> (value: T, registration: Registration) {
        try withAdmission {
            let made = try effect()
            nextID += 1; hooks[nextID] = made.cancel
            return (made.value, Registration(id: nextID, owner: self))
        }
    }

    /// Admission for an effect already covered by an operation-wide cancel hook.
    func withAdmission<T>(_ effect: () throws -> T) throws -> T {
        lock.lock(); defer { lock.unlock() }
        guard !revoked else { throw MCPFailure("cancelled") }
        try admissionCheck()
        return try effect()
    }

    private func remove(_ id: UInt64) { lock.lock(); hooks[id] = nil; lock.unlock() }
}

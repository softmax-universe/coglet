import Foundation
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif

/// Custody of ONE authenticated native-messaging connection, not a browser grant.
/// The server creates this only after code-signature, bearer and pairing checks.
/// Revocation synchronously fences the original runtime before adapter cleanup.
public final class BrowserAuthenticatedRuntimeLease: @unchecked Sendable {
    private let lock = NSLock()
    private var live = true
    private var claimed = false
    private var fence: (@Sendable () -> Void)?

    // Only BrowserBridgeService's authenticated server path may create a lease.
    init() {}

    /// Once-only attachment to the original connection. No successor adoption.
    /// The closure must not re-enter this lease; it is called under its lock so
    /// revocation cannot race an attachment that has not installed its fence.
    public func attach(fence: @escaping @Sendable () -> Void, install: () throws -> Void) throws {
        try lock.withLock {
            guard live, !claimed else { throw BrowserBridgeError.unavailable("Authenticated browser retired") }
            claimed = true
            self.fence = fence
            do { try install() }
            catch {
                live = false; self.fence = nil
                fence()
                throw error
            }
        }
    }

    public var isCurrent: Bool { lock.withLock { live } }

    /// Idempotent, synchronous; callers MUST invoke before native teardown.
    func revoke() {
        lock.withLock {
            guard live else { return }
            live = false
            let originalFence = fence; fence = nil
            originalFence?()
        }
    }
}

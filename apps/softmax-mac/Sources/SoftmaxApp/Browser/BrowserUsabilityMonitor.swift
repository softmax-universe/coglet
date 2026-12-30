import Foundation

/// Read-only display readiness, independent of transport liveness and operation authority.
@MainActor
final class BrowserUsabilityMonitor {
    private var task: Task<Void, Never>?
    private var generation = UUID()

    func stop() {
        generation = UUID()
        task?.cancel()
        task = nil
    }

    func start(bundleID: String?, interval: Duration = .milliseconds(500),
               status: @escaping @MainActor () async throws -> Bool,
               changed: @escaping @MainActor (String?) -> Void) {
        stop()
        changed(nil)
        guard let bundleID else { return }
        let generation = generation
        task = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                let enabled = (try? await status()) == true
                guard !Task.isCancelled, self?.generation == generation else { return }
                changed(enabled ? bundleID : nil)
                // Bounded status reads also fail closed for old extensions. Keep polling
                // while off: the extension deliberately leaves its native port open.
                do { try await Task.sleep(for: interval) } catch { return }
            }
        }
    }
    deinit { task?.cancel() }
}

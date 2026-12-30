import Foundation

/// Native-only recovery for an OS permission refusal. Holds only the person's
/// words, never a capability, tool arguments or an operation to replay.
@MainActor
public final class PermissionRequestRecovery {
    private let notices: BlockedNoticePresenter
    private let timeout: Duration
    private let interval: Duration
    private var generation = UUID()
    private var pending: Task<Void, Never>?

    public init(notices: BlockedNoticePresenter, timeout: Duration = .seconds(120),
                interval: Duration = .milliseconds(250)) {
        self.notices = notices
        self.timeout = min(max(timeout, .zero), .seconds(120))
        self.interval = max(interval, .milliseconds(10))
    }

    public func dismiss() {
        generation = UUID()
        pending?.cancel(); pending = nil
        notices.dismissAll()
    }

    /// `openPermission` must open only the named OS permission, without enabling
    /// app policy. All callbacks stay native-only, outside the app adapter.
    public func show(_ notice: BlockedNotice, turn: String, request: String?,
                     eligible: @escaping @MainActor () -> Bool,
                     openPermission: @escaping @MainActor () -> Void,
                     isGranted: @escaping @MainActor () -> Bool,
                     continueRequest: @escaping @MainActor (String) -> Void) {
        guard pending == nil, eligible() else { return }
        guard let request else {
            // Older/local ingress may not retain the person's words. Keep the
            // useful settings action without inventing a request to continue.
            let fallback = BlockedNotice(id: notice.id, title: notice.title,
                text: "Open the permission settings and allow Softmax. The original request is unavailable, so please ask again afterward.",
                action: notice.action)
            notices.show(fallback, turn: turn) {
                if eligible() { openPermission() }
            }
            return
        }
        let token = generation
        notices.show(notice, turn: turn) { [weak self] in
            guard let self, token == generation, eligible() else { return }
            // Only the affirmative native button reaches an OS prompt or pane.
            openPermission()
            let deadline = ContinuousClock.now.advanced(by: timeout)
            pending = Task { [weak self] in
                while let self, token == generation, !Task.isCancelled, eligible(),
                      ContinuousClock.now < deadline {
                    if isGranted() {
                        pending = nil
                        continueRequest(request)
                        return
                    }
                    do { try await Task.sleep(for: interval) }
                    catch { return }
                }
                guard let self, token == generation else { return }
                pending = nil
                // No persisted continuation across a timeout, restart or relaunch.
            }
        }
    }
}

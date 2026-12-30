import Foundation

/// Native-only recovery. Retains the person's words, never a tool call or its arguments.
/// Neither this owner nor its controls are registered with the app adapter.
@MainActor
public final class BrowserExtensionRecovery {
    private let notices: BlockedNoticePresenter
    private var generation = UUID()
    private var pending: Task<Void, Never>?

    public init(notices: BlockedNoticePresenter) { self.notices = notices }

    public func dismiss() {
        generation = UUID()
        pending?.cancel(); pending = nil
        notices.dismissAll()
    }

    public func show(adapter: BrowserBridgeAdapter, turn: String, request: String?,
                     continueRequest: @escaping @MainActor (String) -> Void) {
        // One probe/card per refusal, not a polling or enable retry loop.
        guard pending == nil else { return }
        let token = generation
        pending = Task { [weak self] in
            await adapter.observeExtensionSetupCancellation { [weak self] outcome in
                guard let self, token == generation else { return }
                switch outcome {
                case .cancelled: dismiss()
                case .enableTimedOut:
                    // The effect may have happened. Cleanup has finished; never resend or
                    // continue. Keep the generation so a later Stop/disconnect dismisses this too.
                    pending?.cancel(); pending = nil
                    notices.dismissAll()
                    notices.show(.extensionEnableFailed, turn: nil)
                }
            }
            guard !Task.isCancelled else { return }
            let supported = (try? await adapter.extensionStatus()) == false
            let connected = await adapter.isConnected
            guard let self, connected, token == generation, !Task.isCancelled else { return }
            let notice: BlockedNotice = supported && request != nil ? .extensionEnable : .extensionOff
            notices.show(notice, turn: turn) { [weak self] in
                guard let self, token == generation, let request else { return }
                pending = Task { [weak self] in
                    do {
                        // Only this native card's action reaches enable; its native confirmation
                        // is still required. No retry on refusal, timeout or a lost reply.
                        try await adapter.enableExtensionFromPersonClick()
                        guard let self, token == generation, !Task.isCancelled else { return }
                        pending = nil
                        continueRequest(request)
                    } catch {
                        guard let self, token == generation, !Task.isCancelled else { return }
                        // The timeout observer publishes the uncertain outcome after kill cleanup.
                        if case BrowserBridgeError.deadlineExceeded = error { return }
                        notices.show(.extensionEnableFailed, turn: nil)
                    }
                }
            }
        }
    }
}

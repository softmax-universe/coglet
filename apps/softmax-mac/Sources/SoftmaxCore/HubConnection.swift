import Foundation

/// One native pairing presentation, not a grant. Dismissal permanently retires
/// it and synchronously cancels only its bound command. No invitation is stored.
@MainActor
public final class HubEnrollmentLifetime {
    public private(set) var isActive = true
    private var command: (id: UUID, cancel: () -> Void)?
    public init() {}
    public func cancel() {
        isActive = false
        let old = command; command = nil
        old?.cancel()
    }
    fileprivate func bind(_ id: UUID, cancel: @escaping () -> Void) throws {
        guard isActive, command == nil else { throw CancellationError() }
        command = (id, cancel)
    }
    fileprivate func check(_ id: UUID) throws {
        guard isActive, command?.id == id else { throw CancellationError() }
    }
    fileprivate func finish(_ id: UUID) {
        if command?.id == id { command = nil }
    }
}

public enum HubLinkEvent: Sendable { case ready(device: String), connected, offline, failed }
public enum HubConnectionState: String, Sendable { case offline, connecting, connected }
public enum HubDestination: Equatable, Sendable { case unknown, local, remote }
@MainActor
public protocol HubLink: AnyObject {
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws
    func connect(_ pairing: HubPairing) throws
    func stop()
}

@MainActor
public final class HubConnection {
    public static let missingEntitlementMessage =
        "App signature is missing Keychain entitlement (-34018). Reinstall a signed Softmax release."
    public private(set) var state: HubConnectionState = .offline
    public private(set) var deviceID: String?
    public private(set) var pairing: HubPairing?
    public var expectsLocalManagedHub = false
    public private(set) var localManagedPairing: HubPairing?
    public var isLocalManaged: Bool {
        pairing == nil && pending == nil && reconnectCommand == nil && (localManagedPairing != nil || expectsLocalManagedHub)
    }
    public func setLocalManagedPairing(_ value: HubPairing?) {
        let targetChanged = localManagedPairing != value
        localManagedPairing = value
        if isLocalManaged {
            destination = .remote
            if ready && (state == .offline || targetChanged) { retryNow() }
        }
        changed?()
    }
    public private(set) var destination: HubDestination = .unknown
    public private(set) var errorMessage: String?
    /// Shared projection of the Settings sign-out action's visibility.
    public var canSignOut: Bool { deviceID != nil || pairing != nil || errorMessage != nil }
    public var changed: (() -> Void)?
    public var onConversation: ((HubConversationEvent) -> Void)?
    public var delegatesLiveVoiceToFace: Bool { state == .connected && (link as? any ConversationHubLink)?.delegatesLiveVoiceToFace == true }
    public var conversationSupported: Bool { state == .connected && (link as? any ConversationHubLink)?.conversationSupported == true }
    public var domainUpdatesSupported: Bool { state == .connected && (link as? any ConversationHubLink)?.domainUpdatesSupported == true }
    /// Where a typed/fallback transcript goes. Enrollment alone makes the
    /// destination `.remote`, but a connected hub that does not speak the
    /// conversation protocol (e.g. a Router 2.2 `coglet-hub`: token broker and
    /// work peering only) executes locally. While a conversation companion is
    /// offline the destination stays `.remote`, so its turns fail closed and are
    /// never run locally or replayed.
    public var conversationDestination: HubDestination {
        destination == .remote && state == .connected && !conversationSupported ? .local : destination
    }
    public func foregroundChanged(_ snapshot: ForegroundSnapshot) {
        try? (link as? any ConversationHubLink)?.foregroundChanged(snapshot)
    }
    public func replyModeChanged(audio: Bool) {
        try? (link as? any ConversationHubLink)?.replyModeChanged(audio: audio)
    }
    public func conversationTurn(text: String, turnID: String, source: ConversationSource, focusSeq: UInt64? = nil) throws {
        guard conversationSupported, let transport = link as? any ConversationHubLink else { throw HubError.unavailable }
        try transport.conversationTurn(text: text, turnID: turnID, source: source, focusSeq: focusSeq)
    }
    public var conversationImagesSupported: Bool { (link as? any ConversationHubLink)?.conversationImagesSupported == true }
    public func conversationImageTurn(text: String, turnID: String, image: ConversationImage) throws {
        guard conversationSupported, let transport = link as? any ConversationHubLink else { throw HubError.unavailable }
        try transport.conversationImageTurn(text: text, turnID: turnID, image: image)
    }
    public func conversationCancel(turnID: String) { try? (link as? any ConversationHubLink)?.conversationCancel(turnID: turnID) }
    public func consumeDomainUpdates(domain: String, turnID: String) throws {
        guard domainUpdatesSupported, let transport = link as? any ConversationHubLink else { throw HubError.unavailable }
        try transport.consumeDomainUpdates(domain: domain, turnID: turnID)
    }
    public func dismissDomainUpdates(domain: String, ids: [String]) throws {
        guard domainUpdatesSupported, let transport = link as? any ConversationHubLink else { throw HubError.unavailable }
        try transport.dismissDomainUpdates(domain: domain, ids: ids)
    }

    private let account: HubAccount
    private let link: any HubLink
    private var generation: UInt64 = 0
    private var running = false
    private var ready = false
    private var retry: Task<Void, Never>?
    private(set) var attempts = 0
    private var pending: HubPairing?
    private struct ReconnectCommand {
        let id: UUID
        let target: HubPairing
        let enrolling: Bool
        let authorize: @MainActor () throws -> Void
        let completion: CheckedContinuation<Void, any Error>
    }
    private var reconnectCommand: ReconnectCommand?
    public init(account: HubAccount, link: any HubLink) {
        self.account = account; self.link = link
        (link as? any ConversationHubLink)?.onConversation = { [weak self] event in self?.onConversation?(event) }
    }

    public func start() {
        guard !running else { return }
        generation &+= 1
        let current = generation
        errorMessage = nil
        retry?.cancel(); retry = nil
        do {
            destination = pairing == nil ? .unknown : .remote
            pairing = try account.store.loadHub()?.withoutInvite
            destination = pairing == nil && !isLocalManaged ? .local : .remote
            let key = try account.identity()
            running = true
            try link.start(key: key) { [weak self] event in
                guard let self, self.running, self.generation == current else { return }
                self.receive(event)
            }
        } catch HubError.missingEntitlement {
            // Only a reinstall repairs the signature: report it and do not retry.
            stopLink()
            errorMessage = Self.missingEntitlementMessage
        } catch {
            stopLink()
            errorMessage = "Cannot load device identity or start hub connection. Retrying…"
            scheduleRetry(restart: true)
        }
        changed?()
    }
    public func enroll(_ value: HubPairing) throws {
        guard reconnectCommand == nil, running, ready, let deviceID,
              value.device == nil || value.device == deviceID else { throw HubError.pairing }
        guard pairing == nil else { throw HubError.pairing }
        if pending != nil {
            guard state == .offline else { throw HubError.pairing }
            // A replacement must not accept a late success from the original channel.
            retry?.cancel(); retry = nil
            stopLink()
            pending = value; attempts = 0
            start()
            return
        }
        pending = value
        attempts = 0
        try connect(value)
    }
    private func connect(_ value: HubPairing) throws {
        retry?.cancel(); retry = nil
        state = .connecting; errorMessage = nil; changed?()
        do { try link.connect(value) }
        catch { state = .offline; errorMessage = "Could not contact the hub."; scheduleRetry(); changed?(); throw error }
    }
    public func mintRealtimeToken(route: VoiceRoute) async throws -> EphemeralRealtimeToken {
        guard state == .connected, let source = link as? any RealtimeHubLink else { throw HubError.unavailable }
        let current = generation
        let token = try await source.mintRealtimeToken(route: route)
        guard state == .connected, generation == current else { throw HubError.unavailable }
        return token
    }
    public func retryNow() {
        guard reconnectCommand == nil else { return }
        guard running else { return }
        guard ready else {
            // A failed process needs a new generation; a connecting one must finish startup.
            return
        }
        guard let target = pending ?? pairing ?? localManagedPairing else { return }
        try? connect(target)
    }
    /// The Mac woke or the network came back. An offline link stops waiting for its
    /// backoff timer: it retries now, and the backoff starts from the beginning.
    public func retryAfterInterruption() {
        guard state == .offline, reconnectCommand == nil else { return }
        if running {
            attempts = 0
            retryNow()
        } else if retry != nil {
            // A restart is waiting. stop() and sign-out leave none, so they stay stopped.
            retry?.cancel(); retry = nil; attempts = 0
            start()
        }
    }
    /// One explicit user/adapter reconnect, bound to a fresh helper generation.
    /// It does not swallow errors or complete merely because connect was queued.
    /// The caller must gate its original custody at every deferred native effect.
    public func reconnectOnce(authorized: @escaping @MainActor () throws -> Void = {}) async throws {
        guard reconnectCommand == nil, pending == nil, let target = pairing else { throw HubError.unavailable }
        try await connectOnce(target, enrolling: false, authorized: authorized)
    }
    /// Enrollment uses the same correlated completion path as reconnect. The
    /// invitation exists only in the live command, never a background retry.
    /// Success requires the helper's actual connection AND persisted enrollment.
    public func enrollOnce(_ target: HubPairing, lifetime: HubEnrollmentLifetime? = nil,
                           authorized: @escaping @MainActor () throws -> Void = {}) async throws {
        guard reconnectCommand == nil, pending == nil, pairing == nil,
              running, ready, let deviceID,
              target.device == nil || target.device == deviceID else { throw HubError.pairing }
        try await connectOnce(target, enrolling: true, lifetime: lifetime, authorized: authorized)
    }
    private func connectOnce(_ target: HubPairing, enrolling: Bool,
                             lifetime: HubEnrollmentLifetime? = nil,
                             authorized: @escaping @MainActor () throws -> Void) async throws {
        try Task.checkCancellation()
        let id = UUID()
        defer { lifetime?.finish(id) }
        let authorize: @MainActor () throws -> Void = {
            try lifetime?.check(id)
            try authorized()
        }
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                var installed = false
                do {
                    try authorized()
                    try lifetime?.bind(id) { [weak self] in self?.finishReconnect(id: id, error: CancellationError()) }
                    retry?.cancel(); retry = nil
                    stopLink()
                    reconnectCommand = ReconnectCommand(id: id, target: target, enrolling: enrolling,
                                                        authorize: authorize, completion: continuation)
                    installed = true
                    let key = try account.identity()
                    // Keychain/storage may block beyond the original custody.
                    // Treat authority/cancellation loss separately from an
                    // ordinary provider error: never re-arm this failed attempt.
                    do { try Task.checkCancellation(); try authorize() }
                    catch { finishReconnect(id: id, error: error); return }
                    let current = generation
                    running = true; state = .connecting; errorMessage = nil
                    try link.start(key: key) { [weak self] event in
                        guard let self, self.running, self.generation == current else { return }
                        if self.reconnectCommand?.id == id { self.receiveReconnect(event, id: id) }
                        else { self.receive(event) }
                    }
                    changed?()
                } catch {
                    if installed { finishReconnect(id: id, error: error, recover: true) }
                    else { continuation.resume(throwing: error) }
                }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.finishReconnect(id: id, error: CancellationError()) }
        }
    }
    private func receiveReconnect(_ event: HubLinkEvent, id: UUID) {
        guard let command = reconnectCommand, command.id == id else { return }
        do { try command.authorize() }
        catch { finishReconnect(id: id, error: error); return }
        do {
            switch event {
            case .ready(let device):
                guard HubPairing.isHex(device),
                      command.target.device == nil || command.target.device == device else { throw HubError.pairing }
                guard !ready else { return }
                deviceID = device; ready = true
                try link.connect(command.target)
            case .connected:
                guard ready else { throw HubError.unavailable }
                try account.store.saveHub(command.target.withoutInvite)
                // Persistence can block past authority. Losing command custody
                // never re-arms its failed attempt as background work.
                do { try command.authorize() }
                catch { finishReconnect(id: id, error: error); return }
                pairing = command.target.withoutInvite; destination = .remote; state = .connected; attempts = 0; errorMessage = nil
                // Keep this exact generation as the normal live connection.
                reconnectCommand = nil
                command.completion.resume()
            case .offline, .failed: throw HubError.unavailable
            }
        } catch { finishReconnect(id: id, error: error, recover: true) }
        changed?()
    }
    private func finishReconnect(id: UUID, error: any Error, recover: Bool = false) {
        guard let command = reconnectCommand, command.id == id else { return }
        reconnectCommand = nil
        retry?.cancel(); retry = nil
        stopLink(); state = .offline
        errorMessage = command.enrolling ? "Could not complete router enrollment." : "Could not complete router reconnection."
        var recover = recover
        if case HubError.missingEntitlement = error { errorMessage = Self.missingEntitlementMessage; recover = false }
        command.completion.resume(throwing: error)
        // Restore the pre-existing product's background connection lifecycle,
        // not this action: no command, continuation or authorization is retained.
        // Explicit stop/sign-out, cancellation and custody refusal do not restart.
        // Enrollment recovery starts ONLY the empty pairing channel: its target
        // was owned by the retired command and was never assigned to pending.
        if recover { scheduleRetry(restart: true) }
        changed?()
    }
    private func receive(_ event: HubLinkEvent) {
        switch event {
        case .ready(let device):
            guard HubPairing.isHex(device) else { receive(.failed); return }
            deviceID = device; ready = true
            retryNow()
        case .connected:
            guard let target = pending ?? pairing ?? localManagedPairing else { return }
            do {
                if !isLocalManaged {
                    try account.store.saveHub(target.withoutInvite)
                    pairing = target.withoutInvite
                }
                pending = nil; destination = .remote
                state = .connected; attempts = 0; errorMessage = nil
            } catch {
                // Keep the pending invitation only in memory for ambiguous-success recovery.
                state = .offline; errorMessage = "Cannot save hub enrollment."; stopLink()
                scheduleRetry(restart: true)
            }
        case .offline:
            state = .offline
            if pending != nil { errorMessage = "Hub unavailable or pairing was not accepted. Retrying…" }
            scheduleRetry()
        case .failed:
            state = .offline; ready = false; errorMessage = "Hub connection stopped. Retrying…"
            stopLink()
            scheduleRetry(restart: true)
        }
        changed?()
    }
    private func stopLink() {
        generation &+= 1; link.stop(); running = false; ready = false
    }
    private func scheduleRetry(restart: Bool = false) {
        retry?.cancel()
        // The local pairing channel must also recover before enrollment.
        guard restart || pending != nil || pairing != nil || localManagedPairing != nil else { return }
        let delay = min(30.0, pow(2.0, Double(min(attempts, 5))) * Double.random(in: 0.8...1.2))
        attempts = min(attempts + 1, 6)
        let current = generation
        retry = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(delay)) } catch { return }
            guard let self, self.generation == current, !Task.isCancelled else { return }
            if restart { self.start() } else { self.retryNow() }
        }
    }
    public func signOut() {
        try? signOutOnce()
    }
    /// Shared completion-bearing reset. Failure remains visible and retryable;
    /// callers must not report successful identity deletion after a store error.
    public func signOutOnce() throws {
        if let id = reconnectCommand?.id { finishReconnect(id: id, error: CancellationError()) }
        retry?.cancel(); retry = nil
        stopLink(); pending = nil; localManagedPairing = nil; state = .offline
        // Keep deviceID until cleanup succeeds so the UI's Sign out stays reachable for retry.
        do { try account.signOut(); pairing = nil; destination = .local; deviceID = nil; errorMessage = nil }
        catch {
            errorMessage = "Sign out could not remove local identity or hub data. Try again."
            if case HubError.missingEntitlement = error { errorMessage = Self.missingEntitlementMessage }
            changed?()
            throw error
        }
        changed?()
    }
    public func stop() {
        if let id = reconnectCommand?.id { finishReconnect(id: id, error: CancellationError()) }
        retry?.cancel(); retry = nil; stopLink(); pending = nil; state = .offline; changed?()
    }
}

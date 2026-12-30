import Foundation
import SoftmaxCore
import SoftmaxRuntime

extension ShellModel {
    func makeReplyController() -> ReplyController {
        let isolated = testing || headlessRoomHost
        let replies = ReplyController(defaults: isolated ? nil : .standard, observesOutput: !isolated)
        replies.onModes = { [weak self, weak replies] old in
            guard let self, let modes = replies?.modes else { return }
            if modes.speaks != old.speaks { hubConnection?.replyModeChanged(audio: modes.speaks) }
            // Muting the Mac leaves speech running unheard; turning voice off stops it.
            if old.voice, !modes.voice { faceHost.silenceReply() }
        }
        return replies
    }

    func recomputePendingDomainUpdates() {
        let filtered = authoritativePendingDomainUpdates.compactMap {
            inFlightDomainConsumes[$0.domain] == nil ? $0.removing(dismissedUpdateIDs) : nil
        }
        if faceHost.pendingDomainUpdates != filtered {
            faceHost.pendingDomainUpdates = filtered
        }
        faceHost.updateFromShell()
    }

    /// Keeps the published value untouched unless access really changed.
    private func updateCompanionAccess(_ change: (inout CompanionAppContext) -> Void) {
        var next = faceHost.appContext
        change(&next)
        if next != faceHost.appContext { faceHost.appContext = next }
    }
    func updateCompanionBrowser(bundleID: String?) { updateCompanionAccess { $0.browserBundleID = bundleID } }

    func applyHubPresenceUpdate(activeApp: String, badge: HubPresenceBadge?, pendingUpdates: [HubPendingDomainUpdate]) {
        updateCompanionAccess { $0.routerReported(activeApp: activeApp, pending: pendingUpdates) }
        faceHost.presenceBadge = badge.map { .init(symbol: $0.symbol, label: $0.label) }
        authoritativePendingDomainUpdates = pendingUpdates
        dismissedUpdateIDs.formIntersection(pendingUpdates.flatMap(\.items).map(\.id))
        inFlightDomainConsumes = inFlightDomainConsumes.filter { domain, _ in
            pendingUpdates.contains { $0.domain == domain }
        }
        recomputePendingDomainUpdates()
    }

    func receiveHubTurnEvent(_ event: HubConversationEvent) {
        if case .placePresence(let places, let pending) = event {
            // Keep unread handling identical; the v9 snapshot owns display metadata.
            applyHubPresenceUpdate(activeApp: "computer", badge: nil, pendingUpdates: pending)
            updateCompanionAccess { $0.routerReported(places: places) }
            faceHost.updateFromShell()
            return
        }
        // No router owns this ID. Even forged/late terminal events must not retire it.
        if let local = localBrowserScroll {
            let id: String?
            switch event {
            case .presenceUpdate, .placePresence: id = nil
            case .speech(let turn, _, _, _), .caption(let turn, _, _),
                 .audio(let turn, _, _, _, _, _), .mood(let turn, _, _, _),
                 .turnDone(let turn), .failed(let turn): id = turn
            }
            if id == local.turn { return }
        }
        faceHost.hubConversation.receive(event)
        let completedTurn: String?
        switch event {
        case .turnDone(let turn), .failed(let turn):
            completedTurn = turn
        case .speech(let turn, _, _, let final) where final:
            completedTurn = turn
        case .audio(let turn, _, _, _, let finalAudio, let final) where finalAudio && final:
            completedTurn = turn
        default:
            completedTurn = nil
        }
        if let completedTurn {
            let before = inFlightDomainConsumes.count
            inFlightDomainConsumes = inFlightDomainConsumes.filter { _, turnID in turnID != completedTurn }
            if inFlightDomainConsumes.count != before {
                recomputePendingDomainUpdates()
            }
        }
    }

    func clearHubPresenceState() {
        extensionRecovery.dismiss()
        permissionRecovery.dismiss()
        updateCompanionAccess { $0.routerDisconnected() }
        faceHost.presenceBadge = nil
        authoritativePendingDomainUpdates.removeAll()
        inFlightDomainConsumes.removeAll()
        dismissedUpdateIDs.removeAll()
        recomputePendingDomainUpdates()
    }

    func cancelHubConversation() {
        retireLocalScroll()
        browserTurnTools.turnCancelled()
        extensionRecovery.dismiss()
        permissionRecovery.dismiss()
        if let turn = faceHost.hubConversation.turn { hubConnection?.conversationCancel(turnID: turn) }
        faceHost.hubConversation.stop()
        if !inFlightDomainConsumes.isEmpty {
            inFlightDomainConsumes.removeAll()
            recomputePendingDomainUpdates()
        }
    }

    /// Closes unread updates without a reply. They return if the router never hears of it.
    func dismissDomainUpdates(domain: String, ids: [String]) {
        guard let connection = hubConnection, !ids.isEmpty else { return }
        dismissedUpdateIDs.formUnion(ids)
        do { try connection.dismissDomainUpdates(domain: domain, ids: ids) } catch { dismissedUpdateIDs.subtract(ids) }
        recomputePendingDomainUpdates()
    }

    func consumeDomainUpdates(domain: String) {
        guard let connection = hubConnection, connection.domainUpdatesSupported,
              inFlightDomainConsumes[domain] == nil else { return }
        ptt.cancel()
        realtimeVoice?.interrupt()
        runtime.cancelOutput()
        stopFacePlayback?(); stopFacePlayback = nil
        cancelHubConversation()
        replies.presenter.clear()
        let turnID = UUID().uuidString.lowercased()
        inFlightDomainConsumes[domain] = turnID
        recomputePendingDomainUpdates()
        faceHost.hubConversation.begin(turnID)
        do {
            try connection.consumeDomainUpdates(domain: domain, turnID: turnID)
        } catch {
            faceHost.hubConversation.stop()
            inFlightDomainConsumes.removeValue(forKey: domain)
            recomputePendingDomainUpdates()
            recordVoiceTurnFailed(VoiceNotices.router)
        }
    }

    /// Pairing is an explicit destination choice. Offline/old paired routers fail
    /// visibly; they must never cause a turn to run locally or be replayed later.
    func deliverConversation(_ text: String, source: ConversationSource, generation: UInt64,
                             localScrollRequest: String? = nil) async throws {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, text.utf8.count <= 4096 else { throw HubError.unavailable }
        // Even a command handled locally supersedes a refused router request.
        // Do this before any await, not only when starting another router turn.
        permissionRecovery.dismiss()
        replies.presenter.clear()
        switch routeLocalScroll(localScrollRequest ?? text, source: source) {
        case .handled:
            guard let operation = localBrowserScroll, operation.action != nil else { return }
            guard await finishLocalAction(operation) else { return }
        case .notApplicable: break
        }
        // Supersede a local operation even when the replacement is another local intent.
        if localBrowserScroll != nil { cancelHubConversation() }
        // Local voice commands ("run Minecraft") are handled on this Mac and never reach the hub.
        // No match, or no enabled plugin: fall through unchanged.
        let launchObserver = source == .voice ? realtimeVoice?.localLaunchObserver() : nil
        let local = await AppLaunchDispatch.$observer.withValue(launchObserver) { await voiceCommands.handle(text) }
        if let handled = local {
            recordLocalTurn(text, source: source, reply: handled.result.reply, succeeded: handled.result.succeeded)
            return
        }
        guard let connection = hubConnection, connection.destination != .unknown else { throw HubError.unavailable }
        if connection.conversationDestination == .remote {
            try startRouterTurn(text, request: text, source: source, on: connection)
        } else {
            guard await runtime.submitTranscript(text, generation: generation) else { throw HubError.unavailable }
        }
    }

    /// `request` is what the person asked for, which `text` may only wrap.
    private func startRouterTurn(_ text: String, request: String, restarted: Bool = false,
                                 source: ConversationSource, on connection: HubConnection) throws {
        cancelHubConversation()
        replies.presenter.clear()
        let id = UUID().uuidString.lowercased()
        faceHost.hubConversation.begin(id)
        browserTurnTools.remember(request: request, turn: id, restarted: restarted)
        do { try connection.conversationTurn(text: text, turnID: id, source: source, focusSeq: source == .voice ? pttFocusSeq : nil) }
        catch { faceHost.hubConversation.stop(); throw error }
        if source == .voice { realtimeVoice?.routerTurnSent(id) }
    }

    /// A fresh request after native consent, not a replay of the refused tool call.
    func continueAfterExtensionEnable(_ request: String) {
        do {
            guard let connection = hubConnection, connection.conversationDestination == .remote else { throw HubError.unavailable }
            try startRouterTurn(Self.restartText(request), request: request, restarted: true, source: .text, on: connection)
        } catch {
            recordVoiceTurnFailed("Chrome access is on, but the request could not be sent. Please ask again.")
        }
    }

    /// Permission recovery resubmits only the person's words, not a browser restart
    /// wrapper or any tool call. All existing action approvals run on the new turn.
    func continueAfterPermissionGrant(_ request: String) {
        do {
            guard let connection = hubConnection, connection.conversationDestination == .remote else { throw HubError.unavailable }
            try startRouterTurn(request, request: request, source: .text, on: connection)
        } catch {
            recordVoiceTurnFailed("Access was granted, but the request could not be sent. Please ask again.")
        }
    }

    /// The Softmax icon in Chrome's toolbar: a click stops the task, the next one restarts it.
    func browserToolbarClicked(_ click: BrowserToolbarClick) {
        switch click {
        case .stop:
            extensionRecovery.dismiss()
            permissionRecovery.dismiss()
            if localBrowserScroll != nil { cancelHubConversation(); return }
            if browserTurnTools.personStopped() { cancelHubConversation() }
        case .restart:
            guard let request = browserTurnTools.stoppedRequest else { return }
            do {
                guard let connection = hubConnection, connection.conversationDestination == .remote else { throw HubError.unavailable }
                try startRouterTurn(Self.restartText(request), request: request, restarted: true, source: .text, on: connection)
            } catch {
                recordVoiceTurnFailed("Could not restart the Chrome task. Check the paired router's connection.")
            }
        }
    }

    /// A new turn knows nothing of the pages the stopped one had open, or how far it got.
    static func restartText(_ request: String) -> String {
        let start = "I stopped your Chrome task and now want you to restart it. "
        let end = "Some steps may already be done, so check in Chrome before you repeat any."
        let text = start + "I had asked: \"\(request)\"\n" + end
        return text.utf8.count <= 4096 ? text : request // The router takes no more than this.
    }
}

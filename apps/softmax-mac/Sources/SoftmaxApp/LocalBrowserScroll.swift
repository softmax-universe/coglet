import AppKit
import Foundation
import OSLog
import SoftmaxCore

/// Identity is invalidated on the main actor before any asynchronous browser cleanup.
@MainActor
final class LocalBrowserScroll {
    let turn = UUID().uuidString.lowercased()
    let direction: LocalBrowserScrollIntent?
    let pageCommand: LocalPageCommand?
    let source: ConversationSource
    let focus: UInt64
    let started = ContinuousClock.now
    var task: Task<Void, Never>?
    init(_ direction: LocalBrowserScrollIntent?, pageCommand: LocalPageCommand? = nil,
         source: ConversationSource, focus: UInt64) {
        self.direction = direction; self.pageCommand = pageCommand; self.source = source; self.focus = focus
    }
    func mark(_ stage: String, _ outcome: String = "pending") {
        // Fixed host-owned labels only; never errors, request text or browser data.
        let elapsed = started.duration(to: .now)
        let ms = min(120_000, max(0, Int(elapsed.components.seconds * 1_000
            + elapsed.components.attoseconds / 1_000_000_000_000_000)))
        Logger(subsystem: "com.softmax.app", category: "local-scroll").info(
            "route=local-scroll direction=\(self.pageCommand?.rawValue ?? self.direction?.rawValue ?? "unknown", privacy: .public) stage=\(stage, privacy: .public) outcome=\(outcome, privacy: .public) elapsed_ms=\(ms)")
    }
}

enum LocalScrollDisposition { case notApplicable, handled }

extension ShellModel {
    /// Production facts are sampled again after join, before any input. The test seam
    /// replaces only this app-context check; adapter policy and generations still apply.
    func localScrollEligible(source: ConversationSource, focus: UInt64) -> Bool {
        if testing, let localScrollContext { return localScrollContext(source, focus) }
        guard browserBridgeActive, let browser = browserService.connectedBundleID,
              let snapshot = foregroundObserver.snapshot, snapshot.seq == focus,
              snapshot.appBundleID == browser,
              let observed = foregroundObserver.observedAt,
              observed.duration(to: .now) < .seconds(15),
              let front = NSWorkspace.shared.frontmostApplication else { return false }
        if front.bundleIdentifier == browser { return true }
        // A typed composer legitimately takes focus from the browser. Voice must still
        // target the exact app at key-down, never a remembered app behind Settings.
        return source == .text && front.bundleIdentifier == Bundle.main.bundleIdentifier
            && NSApp.keyWindow?.identifier?.rawValue == "softmax.chat"
    }

    func routeLocalScroll(_ text: String, source: ConversationSource) -> LocalScrollDisposition {
        let direction = LocalBrowserScrollIntent.parse(text)
        let pageCommand = LocalPageCommand.parse(text)
        guard direction != nil || pageCommand != nil,
              hasWorkingRouter, hubConnection?.conversationSupported == true,
              hubConnection?.conversationDestination == .remote,
              let focus = source == .voice ? pttFocusSeq : foregroundObserver.snapshot?.seq,
              localScrollEligible(source: source, focus: focus) else { return .notApplicable }
        cancelHubConversation()
        let operation = LocalBrowserScroll(direction, pageCommand: pageCommand, source: source, focus: focus)
        operation.mark("admission")
        faceHost.hubConversation.begin(operation.turn)
        localBrowserScroll = operation
        conversationTurns.append(text)
        if conversationTurns.count > 100 { conversationTurns.removeFirst() }
        localTurnRecorded = true
        operation.mark("local_begin")
        operation.task = Task { [weak self, weak operation] in
            guard let self, let operation else { return }
            operation.mark("task_begin")
            let eligible: @MainActor () -> Bool = { [weak self, weak operation] in
                guard let self, let operation, self.localBrowserScroll === operation else { return false }
                return self.localScrollEligible(source: source, focus: focus)
            }
            let outcome: String
            if let command = operation.pageCommand {
                outcome = await self.browserTurnTools.pageEdit(command.edit, turn: operation.turn,
                    eligible: eligible, milestone: { stage, outcome in operation.mark(stage, outcome) })
            } else if let direction = operation.direction {
                outcome = await self.browserTurnTools.scroll(dy: direction.dy, turn: operation.turn,
                    eligible: eligible, milestone: { stage, outcome in operation.mark(stage, outcome) })
            } else { outcome = "uncertain" }
            guard localBrowserScroll === operation, faceHost.hubConversation.turn == operation.turn else { return }
            // Retire before stop invokes callbacks or starts asynchronous task.end.
            localBrowserScroll = nil
            let confirmed = ["returned", "changed", "unchanged"].contains(outcome)
            operation.mark("lifecycle_retired", confirmed ? "returned" : "not_confirmed")
            faceHost.hubConversation.stop()
            if operation.pageCommand != nil {
                let reply: String
                switch outcome {
                case "changed": reply = "The page edit was applied."
                case "unchanged": reply = "The page did not need a change."
                default: reply = "The page edit was not confirmed. It will not be repeated automatically."
                }
                replies.presenter.notice(reply)
            } else if outcome != "returned" {
                replies.presenter.notice("The browser scroll was not confirmed. It will not be repeated automatically.")
            }
        }
        return .handled
    }

    func retireLocalScroll() {
        guard let operation = localBrowserScroll else { return }
        localBrowserScroll = nil
        operation.mark("lifecycle_retired", "cancelled")
        operation.task?.cancel()
    }
}

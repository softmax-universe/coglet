import SwiftUI
import SoftmaxAppSurface
import SoftmaxCore
import SoftmaxRuntime

/// One thing that is wrong, and the place in Settings that shows it.
struct SettingsAttention: Equatable {
    enum Section: Equatable {
        case startup, updates, audio, permissions, cogent, router, runtime, accounts
    }
    let section: Section
    /// A few words, for a menu title.
    let problem: String
    /// A whole sentence, for the callout and VoiceOver.
    let reason: String
    /// Urgent ones reach the menu bar and the callout on other tabs. The rest only mark
    /// their tab, so an optional permission or an update is no permanent warning.
    var urgent = true
    var googleAccounts = false

    var tab: SettingsTab {
        switch section {
        case .startup, .updates: .general
        case .audio: .voice
        case .permissions: .permissions
        case .cogent, .router, .runtime: .connections
        case .accounts: .plugins
        }
    }

    var menuTitle: String {
        let place = switch tab {
        case .voice: "Voice Settings"
        case .connections: "Connections"
        default: tab.rawValue
        }
        return "\(problem) — Open \(place)…"
    }

    struct Inputs {
        var microphone = PermissionStatus.unknown
        var inputMonitoring = PermissionStatus.unknown
        var accessibilityGranted = false
        var screenRecordingGranted = false
        var runtimeFailed = false
        /// The router needs this Mac's runtime to answer, and it is not ready.
        var runtimeNeeded = false
        var routerError: String?
        var routerOffline = false
        var routerPaired = true
        var cogentSignedOut = false
        var cogentRefused = false
        var message: String?
        var voiceFailure: String?
        var voiceNotice: String?
        var googleExpired = false
        var failedAccounts: [String] = []
        var updateAvailable = false
    }

    /// Everything that is wrong, urgent first, then by how much it stops.
    @MainActor static func resolve(_ inputs: Inputs) -> [SettingsAttention] {
        var found: [SettingsAttention] = []
        func add(_ section: Section, _ problem: String, _ reason: String, urgent: Bool = true, google: Bool = false) {
            found.append(.init(section: section, problem: problem, reason: reason, urgent: urgent, googleAccounts: google))
        }
        if inputs.runtimeFailed {
            add(.runtime, "Runtime stopped", "This Mac's runtime stopped with an error.")
        } else if inputs.runtimeNeeded {
            add(.runtime, "Runtime not ready", "This Mac's runtime is not ready.", urgent: false)
        }
        if let error = inputs.routerError {
            add(.router, "Router offline", error)
        } else if inputs.routerOffline {
            add(.router, inputs.routerPaired ? "Router offline" : "No router paired",
                inputs.routerPaired ? "The router is offline." : "No router is paired.", urgent: false)
        }
        if inputs.cogentSignedOut { add(.cogent, "Cogent signed out", "Your cogent is signed out.") }
        if inputs.cogentRefused { add(.cogent, "Cogent access refused", "Cogora refused access to your cogent.") }
        if let message = inputs.message { found.append(classify(message, fromVoice: false)) }
        if let failure = inputs.voiceFailure { found.append(classify(failure, fromVoice: true)) }

        let optional = inputs.accessibilityGranted && inputs.screenRecordingGranted
        let required = [("Microphone", inputs.microphone), ("Input Monitoring", inputs.inputMonitoring)]
        let missing = required.filter { $0.1 != .granted }.map(\.0)
            + (inputs.accessibilityGranted ? [] : ["Accessibility"])
            + (inputs.screenRecordingGranted ? [] : ["Screen Recording"])
        // `unknown` has not been read yet, so it is no reason to alarm anybody.
        let blocked = required.filter { $0.1 != .granted && $0.1 != .unknown }.map(\.0)
        if let first = blocked.first {
            add(.permissions, "\(first) access needed",
                "Push-to-talk needs \(blocked.joined(separator: " and ")) access.")
        } else if !missing.isEmpty || !optional {
            add(.permissions, "Permissions missing",
                "Missing permissions: \(missing.joined(separator: ", ")).", urgent: false)
        }
        if let notice = inputs.voiceNotice { add(.audio, "Voice fallback", notice, urgent: false) }
        if inputs.googleExpired {
            add(.accounts, "Google sign-in expired", "A Google account needs you to sign in again.", google: true)
        }
        for name in inputs.failedAccounts {
            add(.accounts, "\(name) connection failed", "The \(name) connection could not be checked.")
        }
        if inputs.updateAvailable { add(.updates, "Update available", "A Softmax update is available.", urgent: false) }
        return found.filter(\.urgent) + found.filter { !$0.urgent }
    }

    /// Where a sticky message or a failed voice turn belongs.
    @MainActor private static func classify(_ text: String, fromVoice: Bool) -> SettingsAttention {
        let lower = text.lowercased()
        func make(_ section: Section, _ problem: String) -> SettingsAttention {
            .init(section: section, problem: problem, reason: text)
        }
        if text == ShellModel.routerReconnectionFailure { return make(.router, "Router reconnection failed") }
        if lower.hasPrefix("launch at login") { return make(.startup, "Launch at login failed") }
        if lower.contains("relaunch softmax") { return make(.permissions, "Relaunch failed") }
        if lower.contains("runtime") { return make(.runtime, "Runtime rejected the request") }
        if lower.contains("router") { return make(.router, "Router failed") }
        if lower.contains("cogent") { return make(.cogent, "Cogent failed") }
        return fromVoice ? make(.audio, "Voice failed") : make(.startup, "Last action failed")
    }
}

extension ShellModel {
    var settingsAttentions: [SettingsAttention] {
        var inputs = SettingsAttention.Inputs()
        inputs.microphone = permissions.microphone
        inputs.inputMonitoring = permissions.inputMonitoring
        inputs.accessibilityGranted = settingsConsent.accessibility == "granted"
        inputs.screenRecordingGranted = settingsConsent.screenRecording == "granted"
        inputs.runtimeFailed = runtime.state == .error
        if let hub = hubConnection {
            inputs.runtimeNeeded = hub.conversationDestination != .remote && !runtime.canSubmitTranscript
            inputs.routerError = hub.errorMessage
            inputs.routerOffline = hub.state == .offline
            inputs.routerPaired = hub.pairing != nil
        }
        inputs.cogentSignedOut = cogentConnection.offersSignIn
        inputs.cogentRefused = cogentConnection.state == .refused
        inputs.message = message
        inputs.voiceFailure = voiceTurn.failure
        inputs.voiceNotice = voiceRouteNotice
        for service in AccountService.allCases where plugins.isEnabled(service.pluginID) {
            if service == .gmail, accounts.accounts(service).contains(where: \.expired) { inputs.googleExpired = true }
            else if accounts.state(service) == .failed {
                inputs.failedAccounts.append(service == .gmail ? "Google" : service.name)
            }
        }
        inputs.updateAvailable = updates.enabled && updates.updateAvailable
        return SettingsAttention.resolve(inputs)
    }

    var primaryAttentionTab: SettingsTab? { settingsAttentions.first?.tab }

    func attentionReason(for tab: SettingsTab) -> String? {
        let reasons = settingsAttentions.filter { $0.tab == tab }.map(\.reason)
        return reasons.isEmpty ? nil : reasons.joined(separator: " ")
    }

    /// Selects the tab, and the sub-page, that shows what the menu names.
    func routeToAttention() {
        let first = settingsAttentions.first
        selectedTab = first?.tab ?? .connections
        if first?.googleAccounts == true { googleAccountsRequested = true }
    }
}

/// What is wrong, above the first section, with the way to the tab that can fix it.
struct SettingsAttentionBanner: View {
    @ObservedObject var model: ShellModel

    var body: some View {
        let all = model.settingsAttentions
        let here = all.filter { $0.tab == model.selectedTab && $0.urgent }.map(\.reason)
        let elsewhere = all.first.flatMap { $0.urgent && $0.tab != model.selectedTab ? $0 : nil }
        var lines = here
        if let message = model.attentionMessage, !lines.contains(message), elsewhere?.reason != message {
            lines.append(message)
        }
        if let elsewhere { lines.append(elsewhere.reason) }
        return Group {
            if !lines.isEmpty {
                VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[1]) {
                    ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                        Text(line).modifier(SoftmaxErrorText()).textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if let elsewhere {
                        let title = "Go to \(elsewhere.tab.rawValue)"
                        Button(title) {
                            if elsewhere.googleAccounts { model.googleAccountsRequested = true }
                            model.selectedTab = elsewhere.tab
                        }
                        .localOnlySetting(id: "settings.attention.go", registry: model.appControls,
                            route: model.selectedTab.route, label: title, failure: model.appControlFailure)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(SoftmaxDesignTokens.spacing[3])
                .overlay(RoundedRectangle(cornerRadius: SoftmaxDesignTokens.radiusControl).strokeBorder(.orange, lineWidth: 2))
                .padding(.horizontal, SoftmaxDesignTokens.spacing[4])
            }
        }
    }
}

/// A section title, marked when that section holds what needs action.
struct SettingsSectionHeader: View {
    let title: String
    let needsAction: Bool

    init(_ title: String, _ section: SettingsAttention.Section, _ model: ShellModel) {
        self.title = title
        // Optional permissions and updates only mark their tab.
        needsAction = model.settingsAttentions.contains {
            $0.section == section && ($0.urgent || ![.permissions, .updates].contains(section))
        }
    }

    var body: some View {
        if needsAction {
            HStack {
                Text(title)
                StatusPill(title: "Needs action", tone: .attention)
            }
        } else {
            Text(title)
        }
    }
}

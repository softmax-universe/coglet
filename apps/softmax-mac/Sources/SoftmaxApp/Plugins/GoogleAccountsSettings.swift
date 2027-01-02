import SoftmaxAppSurface
import SoftmaxCore
import SwiftUI

/// Navigation only: opening this page never enables a plugin or starts OAuth.
struct GoogleAccountsLink: View {
    @ObservedObject var accounts: ConnectedAccounts
    @ObservedObject var plugins: PluginRegistry
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    let open: () -> Void

    var body: some View {
        let enabled = plugins.isEnabled("gmail")
        let linked = enabled ? accounts.accounts(.gmail) : []
        PluginRow(symbol: "envelope", title: "Google", summary: Self.summary(linked),
                  notes: linked.contains(where: \.expired) ? [PluginNote(text: "Sign in again", isError: true)] : []) {
            Button(action: open) {
                HStack(spacing: 6) {
                    Text(linked.isEmpty ? "Connect" : "\(linked.count)")
                    Image(systemName: "chevron.right").accessibilityHidden(true)
                }
            }
            .accessibilityLabel("Google accounts")
            .localOnlySetting(id: "settings.plugins.google.open", registry: registry,
                route: "plugins", label: "Google accounts", failure: failure)
        }
        .onAppear { if enabled { accounts.look(.gmail) } }
        .onChange(of: enabled) { _, on in if on { accounts.look(.gmail) } }
    }

    static func summary(_ accounts: [LinkedAccount]) -> String {
        let labels = accounts.enumerated().map { LinkedAccountRows.name($0.element, number: $0.offset + 1) }
        return labels.isEmpty ? "Mail, calendar and files. Read-only." : labels.joined(separator: ", ")
    }
}

/// Gmail's accounts, then a switch for each other product. Every product signs in on its own,
/// for reading only, and stays off until its switch is pressed.
struct GoogleAccountsSettings: View {
    @ObservedObject var accounts: ConnectedAccounts
    @ObservedObject var plugins: PluginRegistry
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    let back: () -> Void
    @State private var showsPrivacy = false

    static let separately = "Each one below asks for its own read-only sign-in, and is off until you switch it on."

    var body: some View {
        let enabled = plugins.isEnabled("gmail")
        let state = AccountRow.shown(accounts.state(.gmail), enabled: enabled)
        let linked = enabled ? accounts.accounts(.gmail) : []
        Section {
            Button(action: back) { Label("Back to Plugins", systemImage: "chevron.left") }
                .accessibilityLabel("Back to Plugins")
                .localOnlySetting(id: "settings.plugins.google.back", registry: registry,
                    route: "plugins", label: "Back to Plugins", failure: failure)
            Text("Google").softmaxFont(20, weight: .semibold).accessibilityAddTraits(.isHeader)
        }
        Section {
            ForEach(Array(linked.enumerated()), id: \.element.id) { index, account in
                GoogleAccountCard(account: account, number: index + 1, busy: state == .asking || state == .signingIn,
                                  registry: registry, failure: failure,
                                  makeDefault: { accounts.makeDefault(.gmail, account: account.id) },
                                  signInAgain: { accounts.signInAgain(.gmail, account: account.id) },
                                  disconnect: { accounts.disconnect(.gmail, account: account.id) })
            }
            // Warnings remain visible even when an operation retains an earlier account list.
            ForEach(AccountRow.notes(.gmail, state), id: \.self) { note in
                if note.isError {
                    Text(note.text).modifier(SoftmaxErrorText()).fixedSize(horizontal: false, vertical: true)
                } else {
                    SettingsSectionFooter(note.text)
                }
            }
            // Always disclose the actual wider provider permission before any sign-in action.
            if state == .connected || state == .failed || state == .noKey {
                SettingsSectionFooter(AccountRow.googlePermission)
            }
            if state == .signingIn {
                Button("Open sign-in again") { accounts.openAgain(.gmail) }
                    .localOnlySetting(id: "settings.plugins.google.reopen", registry: registry,
                        route: "plugins", label: "Open Google sign-in again", failure: failure)
            }
            if state == .failed || state == .noKey || state == .unknown {
                Button("Check accounts again") { accounts.look(.gmail) }
                    .localOnlySetting(id: "settings.plugins.google.retry", registry: registry,
                        route: "plugins", label: "Check Google accounts again", failure: failure)
            }
            PluginRow(symbol: "plus", title: "Add a Google account", summary: LinkedAccountRows.addSummary) {
                Button("Add…") {
                    if !enabled { plugins.setEnabled(true, id: "gmail") }
                    accounts.add(.gmail)
                }
                .disabled(state == .asking || state == .signingIn)
                .accessibilityLabel("Add a Google account")
                .localOnlySetting(id: "settings.plugins.google.add", registry: registry,
                    route: "plugins", label: "Add a Google account", failure: failure)
            }
        } header: { SettingsSectionFooter("Accounts").accessibilityAddTraits(.isHeader) }
        Section {
            SettingsRow(title: "Gmail", subtitle: "Search senders, subjects and first lines in the default account. Read-only in Babybear.") {
                LocalSettingsSwitch("Use Gmail on this Mac", isOn: Binding(
                    get: { plugins.isEnabled("gmail") }, set: { plugins.setEnabled($0, id: "gmail") }))
                    .labelsHidden().toggleStyle(.switch)
                    .localOnlySetting(id: "settings.plugins.google.gmail.enabled", registry: registry,
                        route: "plugins", role: "toggle", label: "Use Gmail on this Mac",
                        verbs: ["toggle"], failure: failure)
            }
            SettingsSectionFooter(Self.separately)
            ForEach(AccountService.products, id: \.self) { product($0) }
        } header: { SettingsSectionFooter("What Babybear can read").accessibilityAddTraits(.isHeader) }
        Section {
            Button { showsPrivacy.toggle() } label: {
                Label("Privacy and access", systemImage: showsPrivacy ? "chevron.down" : "chevron.right")
            }
            .accessibilityValue(showsPrivacy ? "Expanded" : "Collapsed")
            .localOnlySetting(id: "settings.plugins.google.privacy", registry: registry,
                route: "plugins", label: "Google privacy and access", failure: failure)
            if showsPrivacy {
                SettingsSectionFooter("You sign in on Google’s page. Softmax never sees your password. Composio keeps your sign-in. Your other Macs use it too if you have the same login name there. Disconnect ends that account’s sign-in for all of them. Switching Gmail or another product off here stops its use on this Mac only, without signing out.")
                SettingsSectionFooter(AccountRow.googlePermission)
                SettingsSectionFooter(AccountService.gmail.descriptor.summary)
                ForEach(AccountService.products, id: \.self) { service in
                    SettingsSectionFooter("\(service.name): \(service.descriptor.summary)")
                }
            }
        }
        .onAppear { if enabled { accounts.look(.gmail) } }
        .onChange(of: enabled) { _, on in if on { accounts.look(.gmail) } }
    }

    /// The switch, and under it the sign-in once it is on.
    @ViewBuilder private func product(_ service: AccountService) -> some View {
        let title = "Use \(service.name) on this Mac"
        SettingsRow(title: service.name, subtitle: service.reads) {
            LocalSettingsSwitch(title, isOn: Binding(
                get: { plugins.isEnabled(service.pluginID) },
                set: { on in
                    plugins.setEnabled(on, id: service.pluginID)
                    if on { accounts.enable(service) } else { accounts.disable(service) }
                }))
                .labelsHidden().toggleStyle(.switch)
                .localOnlySetting(id: "settings.plugins.google.\(service.pluginID).enabled", registry: registry,
                    route: "plugins", role: "toggle", label: title, verbs: ["toggle"], failure: failure)
        }
        if plugins.isEnabled(service.pluginID) {
            AccountRow(accounts: accounts, plugins: plugins, service: service, registry: registry, failure: failure)
        }
    }
}

/// Actions sit below the identity instead of squeezing the address at large text sizes.
/// ViewThatFits wraps the action group on narrow viewports, without truncating button labels.
struct GoogleAccountCard: View {
    let account: LinkedAccount
    let number: Int
    var busy = false
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    let makeDefault: () -> Void
    let signInAgain: () -> Void
    let disconnect: () -> Void
    var frameChanged: ((String, CGRect) -> Void)? = nil

    var identity: PluginRow<EmptyView> {
        let name = LinkedAccountRows.name(account, number: number)
        return PluginRow(symbol: "", title: "Google account \(number)",
                         summary: name, notes: LinkedAccountRows.notes(account),
                         initial: String(name.prefix(1)).uppercased()) { EmptyView() }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            identity.pluginSettingsFrame("identity", report: frameChanged)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) { actions }
                VStack(alignment: .leading, spacing: 8) { actions }
            }
            .disabled(busy)
            // Keep the shared-Mac consequence beside every Disconnect, independent of
            // connection state and the initially collapsed Privacy and access section.
            SettingsSectionFooter(AccountRow.disconnectReach)
                .pluginSettingsFrame("disconnect-warning", report: frameChanged)
        }
    }

    @ViewBuilder private var actions: some View {
        if account.expired {
            button("Sign in again", id: "again", action: signInAgain).buttonStyle(.borderedProminent)
        }
        if account.isDefault {
            SettingsSectionFooter("Default").pluginSettingsFrame("default", report: frameChanged)
        } else if !account.expired {
            button("Make default", id: "default", action: makeDefault)
        }
        button("Disconnect", id: "disconnect", action: disconnect)
    }

    private func button(_ title: String, id: String, action: @escaping () -> Void) -> some View {
        Button(title, action: action)
            .accessibilityLabel("\(title) \(LinkedAccountRows.name(account, number: number))")
            .localOnlySetting(id: "settings.plugins.google.account.\(number).\(id)", registry: registry,
                route: "plugins", label: "\(title) Google account \(number)", failure: failure)
            .pluginSettingsFrame(id, report: frameChanged)
    }
}

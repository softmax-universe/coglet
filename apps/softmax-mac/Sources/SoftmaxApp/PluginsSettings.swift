import SwiftUI
import SoftmaxAppSurface
import SoftmaxCore

/// Built-in capabilities registered as plugins. Registration only: behavior arrives with
/// the follow-up cards listed in docs/design/softmax-mac-plugins.md.
enum BuiltInPlugins {
    static let descriptors: [PluginDescriptor] = [
        // `voice.app-launcher` is registered with its implementation by `ShellModel.voiceCommands`.
        AppLauncherCore.descriptor,
        // `voice.screen-sharing` is registered with its implementation by `ShellModel.voiceCommands`.
        ScreenSharingCore.descriptor,
        MusicControlCore.descriptor,
        SystemVolumeCore.descriptor,
        WindowArrangeCore.descriptor,
        AppleScriptTools.descriptor,
        RemindersCore.descriptor,
        CalendarCore.descriptor,
        ImageGenerationPlugin.descriptor,
        ClipboardCore.descriptor,
        FileFindCore.descriptor,
        MediaGenerationCore.descriptor,
        WebTools.descriptor
    ] + AccountService.allCases.map(\.descriptor)

    /// What Settings search finds under Plugins: each built-in plugin's full name and the title
    /// its row shows. Display surfaces is registered with its implementation by `ShellModel`,
    /// so it is not in `descriptors`. Searching reads names only and enables nothing.
    static let searchNames = (descriptors + [DisplaySurfacesPlugin.descriptor])
        .flatMap { [$0.name, PluginPresentation($0).title] }
        .joined(separator: " ")
}

struct PluginsSettings: View {
    @ObservedObject var model: ShellModel
    private var builtIn: [PluginDescriptor] {
        // The Computer Use switches have their own section under Permissions.
        model.plugins.descriptors.filter { $0.source == .builtIn && !ComputerUseCapability.isSwitch($0.id) }
    }
    private var external: [PluginDescriptor] { model.plugins.descriptors.filter { $0.source != .builtIn } }

    @State private var showsPrivacy = false
    private static let accounts: [AccountService] = [.gmail, .slack, .github]
    private var onThisMac: [PluginDescriptor] {
        builtIn.filter { AccountService(rawValue: $0.id) == nil }
            .sorted { PluginPresentation.order($0.id) < PluginPresentation.order($1.id) }
    }

    @State private var showsGoogle = false

    var body: some View {
        if showsGoogle {
            GoogleAccountsSettings(accounts: model.accounts, plugins: model.plugins,
                                   registry: model.appControls, failure: model.appControlFailure) {
                showsGoogle = false
            }
            .onChange(of: model.googleAccountsRequested) { model.googleAccountsRequested = false }
        } else {
            pluginsList.onAppear(perform: openRequestedAccounts)
                .onChange(of: model.googleAccountsRequested) { openRequestedAccounts() }
        }
    }

    private func openRequestedAccounts() {
        guard model.googleAccountsRequested else { return }
        model.googleAccountsRequested = false
        showsGoogle = true
    }

    @ViewBuilder private var pluginsList: some View {
        Section {
            ForEach(Self.accounts, id: \.self) { service in
                if service == .gmail {
                    GoogleAccountsLink(accounts: model.accounts, plugins: model.plugins,
                                       registry: model.appControls, failure: model.appControlFailure) { showsGoogle = true }
                } else {
                    AccountRow(accounts: model.accounts, plugins: model.plugins, service: service,
                               registry: model.appControls, failure: model.appControlFailure)
                }
            }
            if model.plugins.isEnabled(MusicControlCore.pluginID) {
                SpotifyAccountRow(account: model.spotify, flow: model.spotifySignIn,
                                  registry: model.appControls, failure: model.appControlFailure)
            }
        } header: {
            HStack {
                heading("Accounts")
                if model.settingsAttentions.contains(where: { $0.section == .accounts }) {
                    StatusPill(title: "Needs action", tone: .attention)
                }
            }
        }
        Section {
            ForEach(onThisMac) { descriptor in
                let text = PluginPresentation(descriptor)
                PluginRow(symbol: text.symbol, title: text.title, summary: text.line) { toggle(descriptor) }
                if descriptor.id == SystemVolumeCore.pluginID, model.plugins.isEnabled(descriptor.id) {
                    AppQuitConsentRow(plugins: model.plugins, registry: model.appControls, failure: model.appControlFailure)
                }
                if descriptor.id == MusicControlCore.pluginID, model.plugins.isEnabled(descriptor.id) {
                    MusicAccessRow(music: model.music, registry: model.appControls, failure: model.appControlFailure) {
                        model.openPrivacy("Privacy_Automation")
                    }
                }
                if descriptor.id == AppleScriptTools.pluginID, model.plugins.isEnabled(descriptor.id) {
                    AppleScriptAccessRow(scripts: model.appleScript, registry: model.appControls, failure: model.appControlFailure) {
                        model.openPrivacy("Privacy_Automation")
                    }
                }
            }
        } header: { heading("On this Mac") }
        if model.plugins.isEnabled(ScreenSharingCore.pluginID) { ScreenSharingSettings(model: model) }
        Section("External adapters") {
            ExternalAdapterNotices(discoveryFailed: model.adapterHostSupervisor?.discoveryFailed == true,
                                   isEmpty: external.isEmpty)
            ForEach(external) { descriptor in row(descriptor, subtitle: status(descriptor)) }
            Button("Refresh adapters") {
                guard !model.testing else { return }
                model.adapterHostSupervisor?.refresh()
            }
            .localOnlySetting(id: "settings.adapters.refresh", registry: model.appControls,
                route: "plugins", role: "button", label: "Refresh adapters", failure: model.appControlFailure)
        }
        Section { privacy }
    }

    private func status(_ descriptor: PluginDescriptor) -> String {
        guard case .external(let adapterID) = descriptor.source,
              let adapter = model.adapterHostSupervisor?.adapters.first(where: { $0.id == adapterID }) else { return descriptor.summary }
        return adapter.running ? "Running" : (adapter.failed ? "Unable to start — retrying" : "Stopped")
    }

    private func row(_ descriptor: PluginDescriptor, subtitle: String) -> some View {
        SettingsRow(title: descriptor.name, subtitle: subtitle) { toggle(descriptor) }
    }

    private func toggle(_ descriptor: PluginDescriptor) -> some View {
        // VoiceOver says the name that the row shows.
        let name = PluginPresentation(descriptor).title
        return LocalSettingsSwitch(name, isOn: Binding(
            get: { model.plugins.isEnabled(descriptor.id) },
            set: { model.plugins.setEnabled($0, id: descriptor.id) }))
            .labelsHidden().toggleStyle(.switch)
            .localOnlySetting(id: "settings.plugins.\(descriptor.id).enabled", registry: model.appControls,
                route: "plugins", role: "toggle", label: name,
                verbs: ["toggle"], failure: model.appControlFailure)
    }

    private func heading(_ title: String) -> some View {
        SettingsSectionFooter(title).accessibilityAddTraits(.isHeader)
    }

    /// Every fact that the one-line rows leave out, closed until asked for.
    @ViewBuilder private var privacy: some View {
        Button {
            showsPrivacy.toggle()
        } label: {
            Label("Privacy and access", systemImage: showsPrivacy ? "chevron.down" : "chevron.right")
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(.borderless)
        .accessibilityValue(showsPrivacy ? "Expanded" : "Collapsed")
        .coglet(id: "settings.plugins.privacy", registry: model.appControls, window: "settings", route: "plugins",
            role: "disclosure", label: "Privacy and access", verbs: ["toggle"], value: {
                .map([.init("kind", .text("boolean")), .init("value", .boolean(showsPrivacy))])
            }, failure: model.appControlFailure, invoke: { args in
                guard case .map(let fields) = args,
                      let field = fields.first(where: { $0.key == "value" }),
                      case .boolean(let value) = field.value else { throw ControlRegistryFailure.unsupported }
                showsPrivacy = value
            })
        if showsPrivacy {
            SettingsSectionFooter("You sign in on each service’s own page. Softmax never sees your password. For Gmail, Slack and GitHub, Composio keeps your sign-in. Your other Macs use it too if you have the same login name there, and Disconnect ends it for all of them. Switching an account off here stops its use on this Mac only, without signing out.")
            ForEach(Self.accounts, id: \.self) { service in
                row(service.descriptor, subtitle: service.descriptor.summary)
            }
            SettingsRow(title: "Spotify", subtitle: "Lets you ask for a song, album, artist or playlist by name. Connect opens Spotify in your browser, where you approve it. Signed in, Softmax can find music by name and see your playlists.") { EmptyView() }
            ForEach(onThisMac) { descriptor in
                SettingsRow(title: PluginPresentation(descriptor).title, subtitle: descriptor.summary) { EmptyView() }
            }
        }
    }
}

/// Shared by the real External adapters section and its native layout/contrast fixture.
struct ExternalAdapterNotices: View {
    var discoveryFailed: Bool
    var isEmpty: Bool
    var frameChanged: ((String, CGRect) -> Void)? = nil

    var body: some View {
        SettingsSectionFooter("Only verified Developer ID adapters from this Mac’s private Softmax adapters folder can run. Enable only adapters you trust; macOS consent is still required.")
            .pluginSettingsFrame("external.help", report: frameChanged)
        if discoveryFailed {
            Text("Some installations could not be verified. Check ownership, private permissions, and Developer ID signing.")
                .softmaxFont(SettingsTypography.subtitleSize, weight: SettingsTypography.secondaryWeight)
                .fixedSize(horizontal: false, vertical: true)
                .modifier(SoftmaxErrorText())
                .pluginSettingsFrame("external.error", report: frameChanged)
        }
        if isEmpty {
            SettingsSectionFooter("No verified adapters installed.")
                .pluginSettingsFrame("external.empty", report: frameChanged)
        }
    }
}

extension View {
    /// Observe actual production leaf geometry, not an independent test facsimile.
    func pluginSettingsFrame(_ id: String, report: ((String, CGRect) -> Void)?) -> some View {
        onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { report?(id, $0) }
    }
}

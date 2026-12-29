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
        AppleScriptTools.descriptor,
        RemindersCore.descriptor,
        CalendarCore.descriptor,
        ClipboardCore.descriptor
    ] + AccountService.allCases.map(\.descriptor)
}

struct PluginsSettings: View {
    @ObservedObject var model: ShellModel
    private var builtIn: [PluginDescriptor] { model.plugins.descriptors.filter { $0.source == .builtIn } }
    private var external: [PluginDescriptor] { model.plugins.descriptors.filter { $0.source != .builtIn } }

    @State private var showsPrivacy = false
    private static let accounts: [AccountService] = [.gmail, .slack, .github]
    private var onThisMac: [PluginDescriptor] {
        builtIn.filter { AccountService(rawValue: $0.id) == nil }
            .sorted { PluginPresentation.order($0.id) < PluginPresentation.order($1.id) }
    }

    var body: some View {
        Section {
            ForEach(Self.accounts, id: \.self) { service in
                AccountRow(accounts: model.accounts, plugins: model.plugins, service: service,
                           registry: model.appControls, failure: model.appControlFailure)
            }
            if model.plugins.isEnabled(MusicControlCore.pluginID) {
                SpotifyAccountRow(account: model.spotify, flow: model.spotifySignIn,
                                  registry: model.appControls, failure: model.appControlFailure)
            }
        } header: { heading("Accounts") }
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
                    SpotifyAccountRow(account: model.spotify, flow: model.spotifySignIn,
                                      registry: model.appControls, failure: model.appControlFailure)
                }
                if descriptor.id == AppleScriptTools.pluginID, model.plugins.isEnabled(descriptor.id) {
                    AppleScriptAccessRow(scripts: model.appleScript, registry: model.appControls, failure: model.appControlFailure) {
                        model.openPrivacy("Privacy_Automation")
                    }
                }
                if let service = AccountService(rawValue: descriptor.id), model.plugins.isEnabled(descriptor.id) {
                    AccountRow(accounts: model.accounts, service: service, registry: model.appControls,
                               failure: model.appControlFailure)
                }
            }
        }
        if model.plugins.isEnabled(ScreenSharingCore.pluginID) { ScreenSharingSettings(model: model) }
        Section("External adapters") {
            Text("Only verified Developer ID adapters from this Mac’s private Softmax adapters folder can run. Enable only adapters you trust; macOS consent is still required.")
                .font(.callout).foregroundStyle(.secondary)
            if model.adapterHostSupervisor?.discoveryFailed == true {
                Text("Some installations could not be verified. Check ownership, private permissions, and Developer ID signing.")
                    .font(.callout).foregroundStyle(.secondary)
            }
            if external.isEmpty { Text("No verified adapters installed.").foregroundStyle(.secondary) }
            ForEach(external) { descriptor in row(descriptor, subtitle: status(descriptor)) }
            Button("Refresh adapters") {
                guard !model.testing else { return }
                model.adapterHostSupervisor?.refresh()
            }
            .localOnlySetting(id: "settings.adapters.refresh", registry: model.appControls,
                route: "plugins", role: "button", label: "Refresh adapters", failure: model.appControlFailure)
        }
    }

    private func status(_ descriptor: PluginDescriptor) -> String {
        guard case .external(let adapterID) = descriptor.source,
              let adapter = model.adapterHostSupervisor?.adapters.first(where: { $0.id == adapterID }) else { return descriptor.summary }
        return adapter.running ? "Running" : (adapter.failed ? "Unable to start — retrying" : "Stopped")
    }

    private func row(_ descriptor: PluginDescriptor, subtitle: String) -> some View {
        SettingsRow(title: descriptor.name, subtitle: subtitle) {
            LocalSettingsSwitch(descriptor.name, isOn: Binding(
                get: { model.plugins.isEnabled(descriptor.id) },
                set: { model.plugins.setEnabled($0, id: descriptor.id) }))
                .labelsHidden().toggleStyle(.switch)
                .localOnlySetting(id: "settings.plugins.\(descriptor.id).enabled", registry: model.appControls,
                    route: "plugins", role: "toggle", label: descriptor.name,
                    verbs: ["toggle"], failure: model.appControlFailure)
        }
    }
}

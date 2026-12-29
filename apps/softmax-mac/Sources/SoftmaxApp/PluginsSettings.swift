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
        ClipboardCore.descriptor
    ] + AccountService.allCases.map(\.descriptor)
}

struct PluginsSettings: View {
    @ObservedObject var model: ShellModel
    private var builtIn: [PluginDescriptor] { model.plugins.descriptors.filter { $0.source == .builtIn } }
    private var external: [PluginDescriptor] { model.plugins.descriptors.filter { $0.source != .builtIn } }

    var body: some View {
        Section("Built-in") {
            ForEach(builtIn) { descriptor in
                row(descriptor, subtitle: descriptor.summary)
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

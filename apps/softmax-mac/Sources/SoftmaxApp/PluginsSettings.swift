import SwiftUI
import SoftmaxCore

/// Built-in capabilities registered as plugins. Registration only: behavior arrives with
/// the follow-up cards listed in docs/design/softmax-mac-plugins.md.
enum BuiltInPlugins {
    static let descriptors: [PluginDescriptor] = [
        // `voice.app-launcher` is registered with its implementation by `ShellModel.voiceCommands`.
        AppLauncherCore(launcher: NoAppLauncher()).descriptor,
        .init(id: "surface.screen-sharing", name: "Screen sharing to remote Macs",
              summary: "Share this Mac's screen with a remote Mac (coming soon).", kinds: [.surface]),
        .init(id: "surface.display", name: "Media and web display",
              summary: "Show media and web pages in a Softmax window (coming soon).", kinds: [.surface])
    ]
}

struct PluginsSettings: View {
    @ObservedObject var model: ShellModel
    private var builtIn: [PluginDescriptor] { model.plugins.descriptors.filter { $0.source == .builtIn } }
    private var external: [PluginDescriptor] { model.plugins.descriptors.filter { $0.source != .builtIn } }

    var body: some View {
        Section("Built-in") {
            ForEach(builtIn) { descriptor in row(descriptor, subtitle: descriptor.summary) }
        }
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
            Toggle(descriptor.name, isOn: Binding(
                get: { model.plugins.isEnabled(descriptor.id) },
                set: { model.plugins.setEnabled($0, id: descriptor.id) }))
                .labelsHidden().toggleStyle(.switch)
                .localOnlySetting(id: "settings.plugins.\(descriptor.id).enabled", registry: model.appControls,
                    route: "plugins", role: "switch", label: descriptor.name,
                    verbs: ["toggle"], failure: model.appControlFailure)
        }
    }
}

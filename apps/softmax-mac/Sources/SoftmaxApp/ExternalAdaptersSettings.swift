import SwiftUI

struct ExternalAdaptersSettings: View {
    @ObservedObject var model: ShellModel
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Only verified Developer ID adapters from this Mac’s private Softmax adapters folder can run. Enable only adapters you trust; macOS consent is still required.")
                .font(.callout).foregroundStyle(.secondary)
            if let supervisor = model.adapterHostSupervisor {
                if supervisor.discoveryFailed {
                    Text("Some installations could not be verified. Check ownership, private permissions, and Developer ID signing.")
                        .font(.callout).foregroundStyle(.secondary)
                }
                if supervisor.adapters.isEmpty { Text("No verified adapters installed.").foregroundStyle(.secondary) }
                ForEach(supervisor.adapters) { adapter in
                    SettingsRow(title: adapter.manifest.name,
                        subtitle: adapter.running ? "Running" : (adapter.failed ? "Unable to start — retrying" : "Stopped")) {
                        Toggle(adapter.manifest.name, isOn: Binding(
                            get: { supervisor.adapters.first(where: { $0.id == adapter.id })?.enabled ?? false },
                            set: { supervisor.setEnabled($0, id: adapter.id) }))
                            .labelsHidden().toggleStyle(.switch)
                            .localOnlySetting(id: "settings.adapters.\(adapter.id).enabled", registry: model.appControls,
                                route: "connectedapps", role: "switch", label: adapter.manifest.name,
                                verbs: ["toggle"], failure: model.appControlFailure)
                    }
                }
            } else {
                Text("No verified adapters installed.").foregroundStyle(.secondary)
            }
            Button("Refresh adapters") {
                guard !model.testing else { return }
                model.adapterHostSupervisor?.refresh()
            }
            .localOnlySetting(id: "settings.adapters.refresh", registry: model.appControls,
                route: "connectedapps", role: "button", label: "Refresh adapters", failure: model.appControlFailure)
        }
    }
}

import SwiftUI
import SoftmaxCore
import SoftmaxAppSurface

/// Local-only consent, separate from the pre-existing System volume switch.
struct AppQuitConsentRow: View {
    @ObservedObject var plugins: PluginRegistry
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void

    var body: some View {
        SettingsRow(title: "Allow quitting apps", subtitle: "Let Softmax ask running apps to quit normally. Apps may ask about unsaved work. Never forces a quit.") {
            LocalSettingsSwitch("Allow quitting apps", isOn: Binding(
                get: { plugins.isAppQuittingEnabled },
                set: { plugins.setAppQuittingEnabled($0) }))
                .labelsHidden().toggleStyle(.switch)
                .localOnlySetting(id: "settings.plugins.system.app-quitting", registry: registry,
                    route: "plugins", role: "toggle", label: "Allow quitting apps",
                    verbs: ["toggle"], failure: failure)
        }
    }
}

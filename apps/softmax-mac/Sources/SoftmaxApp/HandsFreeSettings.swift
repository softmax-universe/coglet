import SwiftUI
import SoftmaxCore
import SoftmaxAppSurface

/// Intentionally local-only: an adapter/provider cannot opt the person into capture.
struct HandsFreeSettings: View {
    @Binding var enabled: Bool
    var available: Bool
    var shortcut: String
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    static let controlID = "settings.audio.hands_free"
    static let title = "Hands-Free — live microphone"

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            // Keep the readable, pixel-aligned title outside the disabled native
            // switch. SwiftUI Toggle's detached label sat at x=260.5 at 1x and
            // failed the live contrast audit even with opaque primary ink.
            SettingsRow(title: Self.title) {
                LocalSettingsSwitch(Self.title, isOn: $enabled)
                    .localOnlySetting(id: Self.controlID, registry: registry, route: "hotkey",
                        role: "toggle", label: Self.title, verbs: ["toggle"], failure: failure)
                    .disabled(!available)
            }
            Text("Hands-Free keeps the microphone live, including during replies, and sends speech to your selected provider. Press \(shortcut) or Escape to stop. Requires hardware echo cancellation; unavailable audio routes stay muted.")
                .modifier(SettingsBodyText())
                .fixedSize(horizontal: false, vertical: true)
        }
        .foregroundStyle(.primary)
        .help("Opt in for this session. Your talk shortcut mutes immediately.")
    }
}

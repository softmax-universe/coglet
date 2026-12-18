import SoftmaxAppSurface
import SwiftUI

/// Observe local trust controls in the catalog without granting guests permission
/// to enroll templates or enable Drive. Sensitivity alone
/// is not an authorization boundary: even approved invocations stay unsupported.
@MainActor private extension View {
    func nativeAutomationSetting(id: String, registry: ControlRegistry, role: String, label: String,
                                 verbs: Set<String>, failure: @escaping (ControlRegistryFailure) -> Void) -> some View {
        localOnlySetting(id: id, registry: registry, route: "connectedapps", role: role,
            label: label, verbs: verbs, failure: failure)
    }
}

/// This settings group has no guest-invokable controls. Changes to the
/// automation allowlist and the supervised-drive switch require local UI.
struct MacOSAutomationSettings: View {
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    @Environment(\.colorScheme) private var scheme
    @State private var drive = false
    @State private var finder = false
    private let policy = MacOSAutomationAllowlist.shared

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("macOS automation").modifier(SettingsRowText()).softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
            Toggle(isOn: $drive) {
                Text("Supervised Drive").modifier(SettingsBodyText())
            }
                .onChange(of: drive) { _, enabled in policy.stepEnabled = enabled }
                .nativeAutomationSetting(id: "settings.connectedapps.macos.supervised_drive", registry: registry,
                    role: "toggle", label: "Supervised Drive", verbs: ["toggle"], failure: failure)
            if drive {
                Text("Bring the target app to the front before requesting a step. Each step asks for approval. Press Escape to stop.").modifier(SettingsRowText())
                    .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .medium)
            }
            Toggle(isOn: $finder) {
                Text("Allow Finder window counts by name").modifier(SettingsBodyText())
            }
                .onChange(of: finder) { _, enabled in policy.templateEnabled = enabled }
                .nativeAutomationSetting(id: "settings.connectedapps.macos.finder_window_counts", registry: registry,
                    role: "toggle", label: "Allow Finder window counts by name", verbs: ["toggle"], failure: failure)
            Text("Shortcuts are unavailable until their immutable workflow effects can be reviewed. Existing name allowlists do not authorize execution.").modifier(SettingsRowText())
                .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .medium)
        }
        // Use opaque token ink for the native contrast audit of the policy copy.
        .softmaxFont(SoftmaxDesignTokens.fontBody)
        .foregroundColor(scheme == .dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink)
        .onAppear {
            drive = policy.stepEnabled
            finder = policy.templateEnabled
        }
    }
}

import AppKit
import SoftmaxAppSurface
import SwiftUI

/// Observe local trust controls in the catalog without granting guests permission
/// to enroll templates, enable Drive, or open privacy settings. Sensitivity alone
/// is not an authorization boundary: even approved invocations stay unsupported.
@MainActor private extension View {
    func nativeAutomationSetting(id: String, registry: ControlRegistry, role: String, label: String,
                                 verbs: Set<String>, failure: @escaping (ControlRegistryFailure) -> Void) -> some View {
        coglet(id: id, registry: registry, window: "settings", route: "connectedapps", role: role,
            label: label, sensitive: true, verbs: verbs,
            value: { .map([.init("kind", .text("redacted"))]) }, failure: failure,
            invoke: { _ in throw ControlRegistryFailure.unsupported })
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
            Text("macOS automation").softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
            Toggle("Supervised Drive", isOn: $drive)
                .onChange(of: drive) { _, enabled in policy.stepEnabled = enabled }
                .nativeAutomationSetting(id: "settings.connectedapps.macos.supervised_drive", registry: registry,
                    role: "toggle", label: "Supervised Drive", verbs: ["toggle"], failure: failure)
            if drive {
                Text("Bring the target app to the front before requesting a step. Each step asks for approval. Press Escape to stop.")
                    .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .medium)
                HStack {
                    Button("Accessibility Settings") { openPrivacy("Privacy_Accessibility") }
                        .nativeAutomationSetting(id: "settings.connectedapps.macos.accessibility_settings", registry: registry,
                            role: "button", label: "Accessibility Settings", verbs: ["press"], failure: failure)
                    Button("Input Monitoring Settings") { openPrivacy("Privacy_ListenEvent") }
                        .nativeAutomationSetting(id: "settings.connectedapps.macos.input_monitoring_settings", registry: registry,
                            role: "button", label: "Input Monitoring Settings", verbs: ["press"], failure: failure)
                }
            }
            Toggle("Allow Finder window counts by name", isOn: $finder)
                .onChange(of: finder) { _, enabled in policy.templateEnabled = enabled }
                .nativeAutomationSetting(id: "settings.connectedapps.macos.finder_window_counts", registry: registry,
                    role: "toggle", label: "Allow Finder window counts by name", verbs: ["toggle"], failure: failure)
            Text("Shortcuts are unavailable until their immutable workflow effects can be reviewed. Existing name allowlists do not authorize execution.")
                .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .medium)
        }
        // Resolve against DesignGroup's opaque surface. Hierarchical primary
        // style still fails native contrast for this nested policy copy.
        .softmaxFont(SoftmaxDesignTokens.fontBody)
        .foregroundColor(scheme == .dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink)
        .onAppear {
            drive = policy.stepEnabled
            finder = policy.templateEnabled
        }
    }

    private func openPrivacy(_ pane: String) {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") {
            NSWorkspace.shared.open(url)
        }
    }
}

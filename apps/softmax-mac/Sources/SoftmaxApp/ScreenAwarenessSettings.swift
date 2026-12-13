import SwiftUI
import SoftmaxAppSurface

/// Local opt-in only. TCC permission alone never enables screen capture,
/// and neither an app-control grant nor a guest action may enable this policy.
struct ScreenAwarenessSettings: View {
    let adapter: ScreenCaptureAdapter
    let permitsPermissionRequests: Bool
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    let refreshPermissions: () -> Void
    @State private var busy = false
    @State private var denied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Allow on-demand screen capture until the runtime session ends. Softmax and its overlays are excluded. Disabling purges cached frames; after a runtime restart or relaunch, enable again here.").modifier(SettingsRowText())
            HStack {
                Button("Enable Screen Awareness…") {
                    guard permitsPermissionRequests else { return }
                    busy = true
                    Task { @MainActor in
                        denied = !(await adapter.requestUserOptInPermission())
                        refreshPermissions()
                        busy = false
                    }
                }
                .nativeScreenSetting(id: "settings.privacy.screen_awareness.enable", registry: registry,
                    label: "Enable Screen Awareness", failure: failure)
                Button("Disable Screen Awareness") {
                    guard permitsPermissionRequests else { return }
                    busy = true
                    Task { @MainActor in
                        await adapter.setCaptureEnabled(false)
                        denied = false
                        busy = false
                    }
                }
                .nativeScreenSetting(id: "settings.privacy.screen_awareness.disable", registry: registry,
                    label: "Disable Screen Awareness", failure: failure)
            }
            .disabled(busy)
            if denied {
                Text("Screen Recording permission was not granted. Enable it in macOS System Settings, then try again here.")
            }
        }
        .softmaxFont(SoftmaxDesignTokens.fontBody)
    }
}

/// Commands, not cached state: runtime teardown may revoke capture while this
/// page remains mounted. Neither button claims the adapter is currently enabled.
@MainActor private extension View {
    func nativeScreenSetting(id: String, registry: ControlRegistry, label: String,
                             failure: @escaping (ControlRegistryFailure) -> Void) -> some View {
        coglet(id: id, registry: registry, window: "settings", route: "privacy", role: "button", label: label,
            sensitive: true, verbs: ["press"], value: { .map([.init("kind", .text("redacted"))]) }, failure: failure,
            invoke: { _ in throw ControlRegistryFailure.unsupported })
    }
}

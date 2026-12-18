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
    /// Display mirror only. The adapter actor is the source of truth: this value
    /// is replaced by every state the adapter publishes (including runtime
    /// teardown and session close) and is never read to authorize capture.
    @State private var observedEnabled = false
    @State private var busy = false
    @State private var denied = false

    var body: some View {
        Group {
            SettingsRow(title: "Allow on-demand screen capture",
                subtitle: "Softmax and its overlays are excluded. Turning this off clears cached frames.") {
                LocalSettingsSwitch("Allow on-demand screen capture", isOn: Binding(
                    get: { observedEnabled },
                    set: { change($0) }))
                    .labelsHidden()
                    .toggleStyle(.switch)
                    .disabled(busy)
                    .nativeScreenSetting(id: "settings.privacy.screen_awareness.toggle", registry: registry,
                        label: "Allow on-demand screen capture", failure: failure)
            }
            if denied {
                SettingsSectionFooter("Screen Recording permission was not granted. Enable it in macOS System Settings, then try again here.")
            }
        }
        .softmaxFont(SoftmaxDesignTokens.fontBody)
        // Re-subscribes per mount; the stream yields the current value first, then
        // every adapter change, so a torn-down session flips the switch off.
        .task(id: ObjectIdentifier(adapter)) {
            for await enabled in await adapter.captureEnabledUpdates() {
                observedEnabled = enabled
                if !enabled { busy = false }
            }
        }
    }

    private func change(_ enable: Bool) {
        guard permitsPermissionRequests else { return }
        busy = true
        Task { @MainActor in
            if enable {
                denied = !(await adapter.requestUserOptInPermission())
                refreshPermissions()
            } else {
                await adapter.setCaptureEnabled(false)
                denied = false
            }
            // The switch position comes from the adapter; resync in case no
            // change was published (for example a denied request).
            observedEnabled = await adapter.isCaptureEnabled()
            busy = false
        }
    }
}

/// Commands, not cached state: runtime teardown may revoke capture while this
/// page remains mounted. The control never authorizes anything from guests.
@MainActor private extension View {
    func nativeScreenSetting(id: String, registry: ControlRegistry, label: String,
                             failure: @escaping (ControlRegistryFailure) -> Void) -> some View {
        localOnlySetting(id: id, registry: registry, route: "privacy", role: "toggle", label: label,
            verbs: ["toggle"], failure: failure)
    }
}

import SwiftUI
import SoftmaxAppSurface

/// Session-local opt-in only. TCC permission alone never enables screen capture,
/// and neither an app-control grant nor a guest action may enable this policy.
struct ScreenAwarenessSettings: View {
    let adapter: ScreenCaptureAdapter
    let permitsPermissionRequests: Bool
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    @State private var enabled = false
    @State private var busy = false
    @State private var denied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Screen awareness").softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
            Text("Allow on-demand screen capture for this app session. Softmax and its overlays are excluded. Turning this off purges cached frames; relaunching starts disabled.")
            Button(enabled ? "Disable Screen Awareness" : "Enable Screen Awareness…") {
                guard permitsPermissionRequests else { return }
                busy = true
                Task { @MainActor in
                    if enabled {
                        await adapter.setCaptureEnabled(false)
                        enabled = false
                        denied = false
                    } else {
                        enabled = await adapter.requestUserOptInPermission()
                        denied = !enabled
                    }
                    busy = false
                }
            }
            .disabled(busy)
            .coglet(id: "settings.privacy.screen_awareness", registry: registry,
                window: "settings", route: "privacy", role: "button", label: "Screen awareness",
                sensitive: true, verbs: ["press"],
                value: { .map([.init("kind", .text("redacted"))]) }, failure: failure,
                invoke: { _ in throw ControlRegistryFailure.unsupported })
            if denied {
                Text("Screen Recording permission was not granted. Enable it in macOS System Settings, then try again here.")
            }
        }
        .softmaxFont(SoftmaxDesignTokens.fontBody)
        .task { enabled = await adapter.isCaptureEnabled() }
    }
}

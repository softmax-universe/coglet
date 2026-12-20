import SwiftUI
import CryptoKit
import SoftmaxAppSurface
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif

// Observe these native controls in the app catalog, but never turn app grants
// into permission to modify the browser's trust/origin policy. Even a sensitive
// app invocation is unsupported; only a direct native person gesture can act.
@MainActor extension View {
    func nativeBrowserSetting(id: String, registry: ControlRegistry, role: String, label: String,
                              verbs: Set<String>, failure: @escaping (ControlRegistryFailure) -> Void) -> some View {
        localOnlySetting(id: id, registry: registry, route: "connectedapps", role: role,
            label: label, verbs: verbs, failure: failure)
    }
}

// Full digest keeps the control id bounded and stable as earlier rows disappear,
// without exposing the raw origin in an identifier. Never use array positions.
private func browserOriginRemovalID(_ origin: String) -> String {
    "settings.connectedapps.origin.remove." + SHA256.hash(data: Data(origin.utf8))
        .map { String(format: "%02x", $0) }.joined()
}

/// Settings > Connected Apps tab. Opt-in per browser; honest when a browser cannot be enabled yet.
struct BrowserSettingsView: View {
    @ObservedObject var service: BrowserBridgeService
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    @State private var origin = ""
    @State private var allowed: [String] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Browsers").modifier(SettingsRowText()).fontWeight(.semibold)
            Text("Softmax can drive tabs in a Chromium browser you turn on here. Every submit, purchase or upload still asks you first.").modifier(SettingsRowText())
                // Match Audio's medium body copy: regular strokes at 1× can
                // fail the native contrast audit even with opaque token ink.
                .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .medium)
            ForEach(BrowserKind.allCases, id: \.self) { kind in
                let entry = service.trust.entry(for: kind)
                let reason = service.unavailableReason(kind)
                VStack(alignment: .leading, spacing: 4) {
                    Toggle(isOn: Binding(
                        get: { service.enabled.contains(kind) },
                        set: { $0 ? service.enable(kind) : service.disable(kind) })) {
                            Text(entry?.displayName ?? kind.rawValue)
                                .modifier(SettingsBodyText())
                                // Unavailable browsers keep a disabled control but legible (>=4.5:1) label.
                                .environment(\.isEnabled, true)
                        }
                        .disabled(reason != nil && !service.enabled.contains(kind))
                        .nativeBrowserSetting(id: "settings.connectedapps.browser.\(kind.rawValue)",
                            registry: registry, role: "toggle", label: entry?.displayName ?? kind.rawValue,
                            verbs: ["toggle"], failure: failure)
                    if let reason, !service.enabled.contains(kind) {
                        Text(reason).modifier(SettingsRowText())
                            // Keep unavailable-browser explanations legible at 1×,
                            // just like the introductory policy copy above.
                            .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .medium)
                    }
                    if service.connectedBrowser == kind { Text("Connected").foregroundStyle(.secondary) }
                }
            }
            Text("Allowed sites (none by default)").modifier(SettingsRowText()).fontWeight(.semibold)
            ForEach(allowed, id: \.self) { item in
                HStack {
                    Text(verbatim: item)
                    Spacer()
                    Button("Remove") { service.store.removeAllowedOrigin(item); allowed = service.store.allowedOrigins }
                        .nativeBrowserSetting(id: browserOriginRemovalID(item), registry: registry,
                            role: "button", label: "Remove allowed site", verbs: ["press"], failure: failure)
                }
            }
            HStack {
                TextField("Allowed site origin", text: $origin, prompt: Text(verbatim: "https://example.com"))
                    .textFieldStyle(.roundedBorder)
                    .accessibilityLabel("Allowed site origin")
                    .nativeBrowserSetting(id: "settings.connectedapps.origin", registry: registry,
                        role: "text_field", label: "Allowed site origin", verbs: ["type_text"], failure: failure)
                Button("Allow site") {
                    if service.store.addAllowedOrigin(origin) { origin = ""; allowed = service.store.allowedOrigins }
                }.nativeBrowserSetting(id: "settings.connectedapps.origin.add", registry: registry,
                    role: "button", label: "Allow site", verbs: ["press"], failure: failure)
            }
            // Only offered while a browser is actually connected.
            if service.connectedBrowser != nil {
                Button("Stop browser control now") { service.kill(reason: "user_toolbar_stop") }
                    .nativeBrowserSetting(id: "settings.connectedapps.stop", registry: registry,
                        role: "button", label: "Stop browser control now", verbs: ["press"], failure: failure)
            }
            if let message = service.message { Text(message).foregroundStyle(.secondary).textSelection(.enabled) }
        }
        // Nested browser policy copy uses the same explicit body size and opaque
        // foreground as the surrounding settings, not a default control font or
        // inherited hierarchical tint (both fail the native contrast audit).
        .softmaxFont(SoftmaxDesignTokens.fontBody)
        .foregroundStyle(.primary)
        .onAppear { allowed = service.store.allowedOrigins }
    }
}

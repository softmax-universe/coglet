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

/// Settings > Connected Apps tab. Paired automatically, with a switch per browser; honest when a browser cannot be enabled yet.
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
                        // Whole-point body text and opaque primary ink keep
                        // refusal explanations readable in the native 1× audit.
                        Text(reason).modifier(SettingsBodyText())
                    }
                    setupProgress(kind, entry)
                    if service.enabled.contains(kind) {
                        // Pairing needs no click, so say so where the person can undo it.
                        Text("Softmax turns this on by itself. Turn it off to disconnect, and it stays off.")
                            .modifier(SettingsBodyText())
                    }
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

    /// What is left to do for a browser that is on.
    @ViewBuilder private func setupProgress(_ kind: BrowserKind, _ entry: BrowserTrustEntry?) -> some View {
        switch service.setupState(kind) {
        case .off: EmptyView()
        case .connected:
            Text(allowed.isEmpty ? "Connected. Allow a site below so Softmax can use it." : "Connected.")
                .modifier(SettingsBodyText())
        case .waitingForExtension:
            Text("Waiting for the Softmax extension. Make sure \(entry?.displayName ?? kind.rawValue) is open and the extension is installed. It connects by itself within a minute.")
                .modifier(SettingsBodyText())
            if let entry, let page = entry.storePage {
                Button("Get the extension…") { Self.open(page, in: entry) }
                    .nativeBrowserSetting(id: "settings.connectedapps.extension.\(kind.rawValue)", registry: registry,
                        role: "button", label: "Get the extension", verbs: ["press"], failure: failure)
            } else {
                Text("The extension isn’t in the Chrome Web Store yet.").modifier(SettingsBodyText())
            }
        }
    }

    /// The store page only helps in the browser being set up, not the default one.
    private static func open(_ page: URL, in entry: BrowserTrustEntry) {
        guard let app = NSWorkspace.shared.urlForApplication(withBundleIdentifier: entry.bundleID) else {
            NSWorkspace.shared.open(page); return
        }
        NSWorkspace.shared.open([page], withApplicationAt: app, configuration: NSWorkspace.OpenConfiguration())
    }
}

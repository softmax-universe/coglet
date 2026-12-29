import SwiftUI
import AppKit
import CoreImage
import UniformTypeIdentifiers
import SoftmaxCore
import SoftmaxAppSurface

/// Shared Configure surface; the host owns its existing group and navigation.
struct HubSettings: View {
    @ObservedObject var model: ShellModel
    /// Host window/route and id namespace; Settings defaults, onboarding overrides.
    var window = "settings"
    var route = "connectedapps"
    var idPrefix = "settings.hub"
    /// Debug-only identity warning. Onboarding omits it: the extra lines overflow
    /// the onboarding ScrollView and mount unregistered native scroller controls.
    var showsDevelopmentWarning = true
    @State private var pairing = false
    @State private var confirmSignOut = false
    @State private var identityExpanded = false
    @ViewBuilder private var hubPrimaryAction: some View {
        if model.hubConnection?.pairing != nil {
            if model.hubConnection?.state != .connected {
                CogletAsyncButton("Reconnect router", id: "\(idPrefix).reconnect", registry: model.appControls, window: window,
                    route: route, failure: model.appControlFailure,
                    userFailure: { model.message = ShellModel.routerReconnectionFailure }) { context in
                        guard let connection = model.hubConnection else { throw ControlRegistryFailure.unavailable }
                        try await connection.reconnectOnce(authorized: { if let context { try context.perform {} } })
                    }
            }
        } else {
            CogletButton("Pair router…", id: "\(idPrefix).pair", registry: model.appControls, window: window,
                    route: route, sensitive: true, failure: model.appControlFailure) { model.configureHub(); pairing = true }
                .disabled(model.hubConnection?.state == .connecting && model.hubConnection?.isLocalManaged != true)
        }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[2]) {
            SettingsRow(title: "Router", subtitle: model.hubConnection?.pairing == nil
                ? "Pair this device using a code or QR image from your router. You can finish setup without pairing." : nil) {
                HStack(spacing: 10) {
                    StatusPill(title: model.hubStatus, tone: model.hubConnection?.state == .connected ? .good : .neutral)
                        .accessibilityIdentifier("hub.status")
                    hubPrimaryAction
                }
            }
            #if SOFTMAX_TEST_HOST
            if showsDevelopmentWarning {
                Text("Development identity — local unencrypted file, separate from production Keychain. Use only test routers.").modifier(SettingsRowText())
                    .accessibilityIdentifier("hub.development-warning")
            }
            #endif
            if let name = model.hubConnection?.pairing?.name { Text(name).textSelection(.enabled) }
            if let device = model.hubConnection?.deviceID {
                DisclosureGroup(isExpanded: $identityExpanded) {
                    Text(device).textSelection(.enabled).lineLimit(nil).accessibilityIdentifier("hub.device-id").modifier(SettingsRowText())
                    CogletButton("Copy device ID", id: "\(idPrefix).copy_device_id", registry: model.appControls,
                        window: window, route: route, failure: model.appControlFailure) {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(device, forType: .string)
                    }
                } label: {
                    // Keep the disclosure identifier off the expanded children.
                    Text("Device identity").modifier(SettingsRowText())
                        .coglet(id: "\(idPrefix).device_identity", registry: model.appControls, window: window, route: route,
                            role: "disclosure", label: "Device identity", verbs: ["toggle"], value: {
                                .map([.init("kind", .text("boolean")), .init("value", .boolean(identityExpanded))])
                            }, failure: model.appControlFailure, invoke: { args in
                                guard case .map(let fields) = args,
                                      let field = fields.first(where: { $0.key == "value" }), case .boolean(let value) = field.value else {
                                    throw ControlRegistryFailure.unsupported
                                }
                                identityExpanded = value
                            })
                }
            }
            if let error = model.hubConnection?.errorMessage {
                Text(error).modifier(SoftmaxErrorText())
            }
            if let connection = model.hubConnection, connection.canSignOut && !connection.isLocalManaged {
                CogletButton("Sign out…", id: "\(idPrefix).sign_out", registry: model.appControls, window: window,
                        route: route, sensitive: true, failure: model.appControlFailure) { confirmSignOut = true }
            }
        }
        .sheet(isPresented: $pairing) { HubPairingSheet(model: model, idPrefix: idPrefix) }
        .sheet(isPresented: $confirmSignOut) {
            HubSignOutSheet(model: model)
        }
    }
}

/// App-owned confirmation mounts the real visible controls; no system-dialog
/// proxy or separate automation implementation.
private struct HubSignOutSheet: View {
    @ObservedObject var model: ShellModel
    @Environment(\.dismiss) private var dismiss
    @State private var failed = false
    var body: some View {
        VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[3]) {
            Text("Remove this device’s local identity and router enrollment?").fontWeight(.semibold)
            Text("A new device identity and a new invitation will be needed to pair again. This does not revoke the old device on the router.")
            if failed { Text("Sign out could not remove local identity or hub data. Try again.").modifier(SoftmaxErrorText()) }
            HStack {
                CogletButton("Cancel", id: "hub.sign_out.cancel", registry: model.appControls,
                    window: "sign_out_confirmation", route: "sign_out", failure: model.appControlFailure) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Spacer()
                CogletAsyncButton("Sign out", id: "hub.sign_out.confirm", registry: model.appControls,
                    window: "sign_out_confirmation", route: "sign_out", sensitive: true,
                    failure: model.appControlFailure, userFailure: { failed = true }) { context in
                        // Identity mutation remains refused until native terminal
                        // reconciliation is qualified; native user path is unchanged.
                        guard context == nil else { throw ControlRegistryFailure.unsupported }
                        let command = {
                            guard let connection = model.hubConnection else { throw HubError.unavailable }
                            model.localHubSupervisor?.stop()
                            model.computerBridge?.stop()
                            try connection.signOutOnce()
                            dismiss()
                            if !model.testing { model.configureHub() }
                        }
                        do { if let context { try context.perform(command) } else { try command() } }
                        catch {
                            if let context { try? context.perform { failed = true } } else { failed = true }
                            throw error
                        }
                    }
            }
        }.padding(SoftmaxDesignTokens.spacing[4]).frame(width: 440).modifier(SoftmaxTheme())
            .onAppear { model.signOutConfirmationOpen = true }
            .onDisappear { model.signOutConfirmationOpen = false }
            .background(AppSheetOwner { old, new in
                if new != nil || model.signOutNativeWindow === old {
                    model.signOutNativeWindow = new
                    model.synchronizeAppSurface?()
                }
            })
    }
}

private struct HubPairingSheet: View {
    @ObservedObject var model: ShellModel
    private var window: String { "hub_pairing" }
    private var route: String { manual ? "manual" : "code" }
    let idPrefix: String
    @Environment(\.dismiss) private var dismiss
    @State private var code = ""
    @State private var manual = false
    @State private var name = ""
    @State private var node = ""
    @State private var address = ""
    @State private var relay = ""
    @State private var invite = ""
    @State private var error: String?
    @State private var inputEdited = false
    @State private var enrollmentLifetime = HubEnrollmentLifetime()
    @FocusState private var focusedField: String?
    @State private var fieldAnchors: [String: NativeFieldAnchor] = Dictionary(uniqueKeysWithValues: [
        "pairing.code", "pairing.router_name", "pairing.router_node", "pairing.router_addresses",
        "pairing.relay_url", "pairing.invitation"
    ].map { ($0, NativeFieldAnchor()) })
    private var configuration: HubPairing? {
        if !manual { return try? HubPairing.parse(code) }
        var fields: [String: Any] = ["name": name, "hub": node,
            "addresses": address.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }]
        if !relay.isEmpty { fields["relay"] = relay }
        if !invite.isEmpty { fields["invite"] = invite }
        guard let data = try? JSONSerialization.data(withJSONObject: fields) else { return nil }
        return try? HubPairing.parse(String(decoding: data, as: UTF8.self))
    }
    private var validation: String? {
        guard inputEdited, configuration == nil else { return nil }
        guard manual else {
            return "Paste the complete router pairing envelope in JSON format, or import its QR image. The envelope must include a router name, pinned node ID and valid IP:port addresses. Ask your router administrator for a new code if it is incomplete."
        }
        // Diagnose fields through the same parser, never by rendering its errors
        // or loosening its rules. Synthetic defaults are local validation only;
        // configuration above remains the sole source for enrollment.
        let baseline: [String: Any] = ["name": "Router", "hub": String(repeating: "a", count: 64), "addresses": [String]()]
        let candidates: [(String, Any, String)] = [
            ("name", name, "Router name: enter 1–128 characters without control characters."),
            ("hub", node, "Pinned router node ID: enter exactly 64 lowercase hexadecimal characters."),
            ("addresses", address.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) },
             "Router addresses: use at most 16 IP:port addresses separated by commas, with ports from 1 to 65535. Use brackets around IPv6 addresses; hostnames are not supported."),
            ("relay", relay, "Relay URL: use HTTPS with a host, no credentials or fragment, and at most 2048 UTF-8 bytes."),
            ("invite", invite, "Invitation: enter exactly 64 lowercase hexadecimal characters, or leave it empty for an enrolled device.")
        ]
        for (key, value, message) in candidates {
            if (key == "relay" && relay.isEmpty) || (key == "invite" && invite.isEmpty) { continue }
            var fields = baseline
            fields[key] = value
            guard let data = try? JSONSerialization.data(withJSONObject: fields),
                  (try? HubPairing.parse(String(decoding: data, as: UTF8.self))) != nil else { return message }
        }
        return "Manual router configuration is too large. Shorten the fields or use a complete pairing envelope from your router."
    }
    private func edited(_ binding: Binding<String>) -> Binding<String> {
        Binding(get: { binding.wrappedValue }, set: {
            // Native fields can write their initial value while mounting. That
            // is not an edit and must not reveal errors on an untouched sheet.
            guard binding.wrappedValue != $0 else { return }
            binding.wrappedValue = $0
            inputEdited = true
            error = nil
        })
    }
    var body: some View {
        VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[3]) {
            Text("Pair router").softmaxFont(SoftmaxDesignTokens.fontTitle, weight: .semibold)
            ScrollView {
                VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[2]) {
                    Text("Copy this device’s public ID in Settings and use it when creating the router invitation. Paste the local pairing envelope or import its QR image; no lookup service is contacted.")
                    SecureField("Pairing code", text: edited($code))
                        .pairingField("pairing.code", "Pairing code", edited($code), secure: true, sheet: self).disabled(manual)
                    CogletButton("Import QR image…", id: "\(idPrefix).pairing.import_qr", registry: model.appControls,
                        window: window, route: route, sensitive: true, adapterSynchronous: false, failure: model.appControlFailure, action: importQR)
                        .disabled(manual)
                    DisclosureGroup(isExpanded: $manual) {
                        VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[2]) {
                            TextField("Router name", text: edited($name))
                                .pairingField("pairing.router_name", "Router name", edited($name), secure: false, sheet: self)
                            TextField("Pinned router node ID (64 lowercase hex)", text: edited($node))
                                .pairingField("pairing.router_node", "Pinned router node ID", edited($node), secure: false, sheet: self)
                            TextField("IP:port addresses, comma-separated", text: edited($address))
                                .pairingField("pairing.router_addresses", "Router addresses", edited($address), secure: false, sheet: self)
                            TextField("HTTPS relay URL (optional)", text: edited($relay))
                                .pairingField("pairing.relay_url", "Relay URL", edited($relay), secure: false, sheet: self)
                            SecureField("Invitation (64 lowercase hex, optional for enrolled device)", text: edited($invite))
                                .pairingField("pairing.invitation", "Invitation", edited($invite), secure: true, sheet: self)
                        }.padding(.top, SoftmaxDesignTokens.spacing[1])
                    } label: {
                        // Scope the identifier/registration to the native header.
                        // Applying it to the group overwrites the AX identifiers
                        // of every expanded child, including the secure field.
                        Text("Developer: manual router address")
                            .coglet(id: "\(idPrefix).pairing.manual", registry: model.appControls, window: window, route: route,
                                role: "disclosure", label: "Developer: manual router address", sensitive: true,
                                verbs: ["toggle"], value: { .map([.init("kind", .text("redacted"))]) },
                                failure: model.appControlFailure, invoke: { args in
                                    guard case .map(let fields) = args,
                                          let field = fields.first(where: { $0.key == "value" }), case .boolean(let value) = field.value else {
                                        throw ControlRegistryFailure.unsupported
                                    }
                                    manual = value
                                })
                    }
                    if let validation {
                        Text(validation).modifier(SoftmaxErrorText())
                            .fixedSize(horizontal: false, vertical: true)
                            .accessibilityIdentifier("hub.pairing.validation")
                    }
                    if let error { Text(error).modifier(SoftmaxErrorText()) }
                    if !model.testing && model.hubConnection?.deviceID == nil {
                        Text("Preparing device identity… Close this sheet and retry if the router helper is unavailable.")
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            HStack {
                CogletButton("Cancel", id: "\(idPrefix).pairing.cancel", registry: model.appControls, window: window,
                    route: route, failure: model.appControlFailure) {
                        enrollmentLifetime.cancel(); clearSecrets(); dismiss()
                    }.keyboardShortcut(.cancelAction)
                Spacer()
                CogletAsyncButton("Connect router", id: "\(idPrefix).pairing.connect", registry: model.appControls, window: window,
                    route: route, sensitive: true, failure: model.appControlFailure,
                    action: connect)
                    .disabled(configuration == nil || (!model.testing && model.hubConnection?.deviceID == nil))
                    .keyboardShortcut(.defaultAction)
            }
        }.padding(SoftmaxDesignTokens.spacing[4]).frame(width: 500, height: 440)
            // Give the sheet's native content group a useful description while
            // preserving each field, disclosure and action as a separate child.
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Pair router")
            .accessibilityIdentifier("hub.pairing.sheet")
            .modifier(SoftmaxTheme())
            .onAppear {
                model.hubPairingRoute = route
                #if SOFTMAX_TEST_HOST
                if model.testing && ProcessInfo.processInfo.arguments.contains("--sdk-wire-proof-directory") {
                    model.wireProofSecureCode = { code }
                }
                #endif
            }
            .onChange(of: manual) { _, _ in
                model.hubPairingRoute = route
                error = nil
            }
            .onDisappear {
                enrollmentLifetime.cancel(); clearSecrets(); model.hubPairingRoute = nil
                #if SOFTMAX_TEST_HOST
                model.wireProofSecureCode = nil
                #endif
            }
            .background(AppSheetOwner { old, new in
                if new != nil || model.hubPairingNativeWindow === old {
                    model.hubPairingNativeWindow = new
                    model.synchronizeAppSurface?()
                }
            })
    }
    @MainActor fileprivate func registerField(_ view: some View, _ id: String, _ label: String, _ text: Binding<String>, secure: Bool) -> some View {
        let anchor = fieldAnchors[id]!
        // An empty field's placeholder is not a native accessibility label.
        return view.accessibilityLabel(label).focused($focusedField, equals: id)
            .background(NativeFieldProbe(anchor: anchor).accessibilityHidden(true))
            .coglet(id: "\(idPrefix).\(id)", registry: model.appControls, window: window, route: route,
            role: secure ? "secure_field" : "text_field", label: label, sensitive: true, secure: secure,
            verbs: ["type_text"], value: {
                // Secure fields never expose their binding to the registry.
                secure ? .map([.init("kind", .text("redacted"))])
                       : .map([.init("kind", .text("text")), .init("value", .text(text.wrappedValue))])
            }, focus: { NativeControlFocus.clearOtherWindows(except: model.hubPairingNativeWindow); focusedField = id; return true },
            focused: { NativeControlFocus.isTextFocus(focusedField == id, field: anchor.view, in: model.hubPairingNativeWindow) },
            focusSettles: true,
            failure: model.appControlFailure, invoke: { args in
                guard case .map(let fields) = args,
                      let field = fields.first(where: { $0.key == "value" }), case .text(let value) = field.value else {
                    throw ControlRegistryFailure.unsupported
                }
                text.wrappedValue = value
            })
    }
    private func clearSecrets() {
        code = ""; invite = ""; name = ""; node = ""; address = ""; relay = ""
        manual = false; inputEdited = false; error = nil
    }
    @MainActor private func connect(context: ControlRegistry.EffectContext?) async throws {
        // Completing real enrollment changes identity authority. Keep the shared
        // native command but refuse adapters until that terminal path is qualified.
        guard context == nil else { throw ControlRegistryFailure.unsupported }
        guard let configuration else { throw HubError.pairing }
        guard !model.testing, let connection = model.hubConnection else {
            throw HubError.unavailable
        }
        do {
            try await connection.enrollOnce(configuration, lifetime: enrollmentLifetime,
                                            authorized: { if let context { try context.perform {} } })
            guard enrollmentLifetime.isActive else { throw CancellationError() }
            // Do not dismiss (and retire the mount) until actual persisted
            // completion. The same command is used for user and adapter presses.
            if let context { try context.perform { clearSecrets(); dismiss() } }
            else { clearSecrets(); dismiss() }
        } catch {
            guard enrollmentLifetime.isActive else { throw error }
            let showError = { self.error = "Could not complete pairing. Check the invitation’s device ID and router configuration." }
            if let context { try? context.perform(showError) } else { showError() }
            throw error
        }
    }
    private func importQR() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.png, .jpeg, .heic, .tiff]
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
            guard let size = attributes[.size] as? NSNumber, size.intValue <= 10 * 1024 * 1024,
                  let image = CIImage(contentsOf: url),
                  let detector = CIDetector(ofType: CIDetectorTypeQRCode, context: nil,
                                           options: [CIDetectorAccuracy: CIDetectorAccuracyHigh]) else { throw HubError.pairing }
            let values = detector.features(in: image).compactMap { ($0 as? CIQRCodeFeature)?.messageString }
            guard values.count == 1, let value = values.first, (try? HubPairing.parse(value)) != nil else { throw HubError.pairing }
            code = value; inputEdited = true; error = nil
        } catch { self.error = "Choose an image containing one valid router pairing QR code." }
    }
}

/// Captures only this view's actual AppKit sheet. It never dismisses a foreign
/// sheet or treats all native modals as qualified merely because a flag is set.
struct AppSheetOwner: NSViewRepresentable {
    let changed: (NSWindow?, NSWindow?) -> Void
    final class Probe: NSView {
        var changed: ((NSWindow?, NSWindow?) -> Void)?
        weak var previous: NSWindow?
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            publish(window)
        }
        func publish(_ next: NSWindow?) {
            guard previous !== next else { return }
            let old = previous
            previous = next
            changed?(old, next)
        }
    }
    func makeNSView(context: Context) -> Probe {
        let view = Probe()
        view.changed = changed
        return view
    }
    func updateNSView(_ view: Probe, context: Context) {
        view.changed = changed
        view.publish(view.window)
    }
    static func dismantleNSView(_ view: Probe, coordinator: ()) {
        view.publish(nil)
        view.changed = nil
    }
}

private extension View {
    /// All pairing fields are identity-pairing input: sensitive always, secure for secrets.
    @MainActor func pairingField(_ id: String, _ label: String, _ text: Binding<String>, secure: Bool, sheet: HubPairingSheet) -> some View {
        sheet.registerField(self, id, label, text, secure: secure)
    }
}

import CoreGraphics
import SoftmaxAppSurface
import SoftmaxCore
import SwiftUI

/// The Computer Use master switches. Local only: a guest can see them but not change them.
struct ComputerUseSettings: View {
    @ObservedObject var plugins: PluginRegistry
    let registry: ControlRegistry
    let failure: (ControlRegistryFailure) -> Void
    let permitsPermissionRequests: Bool
    let openPrivacy: (String) -> Void
    /// Observe production leaf geometry, for the native clipping test.
    var frameChanged: ((String, CGRect) -> Void)? = nil

    var body: some View {
        Section {
            ForEach(ComputerUseCapability.allCases, id: \.self) { capability in
                row(capability)
                if let guide = ManualPermissionGuide.guide(for: capability) {
                    help(guide, button: ManualPermissionGuide.offersSettings(for: capability))
                }
            }
        } header: {
            Text("Computer Use")
        } footer: {
            SettingsSectionFooter("All are off until you turn them on here. While one is on, Softmax acts without asking for each step.")
                .pluginSettingsFrame("computeruse.footer", report: frameChanged)
        }
    }

    private func row(_ capability: ComputerUseCapability) -> some View {
        SettingsRow(title: capability.title,
            subtitle: capability.isAvailable ? capability.summary : "Not in this version yet. " + capability.summary) {
            LocalSettingsSwitch(capability.title, isOn: Binding(
                get: { capability.isAvailable && plugins.isEnabled(capability.pluginID) },
                set: { set(capability, $0) }))
                .labelsHidden().toggleStyle(.switch)
                .disabled(!capability.isAvailable)
                .localOnlySetting(id: "settings.computeruse.\(capability.rawValue).enabled", registry: registry,
                    route: "privacy", role: "toggle", label: capability.title, verbs: ["toggle"], failure: failure)
                .pluginSettingsFrame("computeruse.\(capability.rawValue).toggle", report: frameChanged)
        }
        .pluginSettingsFrame("computeruse.\(capability.rawValue).row", report: frameChanged)
    }

    private func help(_ guide: ManualPermissionGuide, button: Bool) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            SettingsSectionFooter(guide.explanation)
            if button {
                Button(guide.button) { openPrivacy(guide.privacyPane) }
                    .localOnlySetting(id: "settings.computeruse.\(guide.id)_settings", registry: registry,
                        route: "privacy", label: guide.button, failure: failure)
                    .pluginSettingsFrame("computeruse.\(guide.id).button", report: frameChanged)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func set(_ capability: ComputerUseCapability, _ on: Bool) {
        guard capability.isAvailable else { return }
        plugins.setEnabled(on, id: capability.pluginID)
        // The person's own click is the moment to ask macOS. A later grant works without another click.
        if on, capability == .screen || capability == .monitor, permitsPermissionRequests, !CGPreflightScreenCaptureAccess() {
            _ = CGRequestScreenCaptureAccess()
        }
    }
}

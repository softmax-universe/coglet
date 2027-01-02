import AppKit
import ApplicationServices
import AVFoundation
import CoreGraphics
import ServiceManagement
import SwiftUI
import SoftmaxAppSurface
import SoftmaxCore

struct PermissionsSettings: View {
    @ObservedObject var model: ShellModel

    private var granted: Set<GuidedPermission> { model.guidedPermissions.granted(model) }

    var body: some View {
        let granted = granted
        Section {
            summaryRow(granted: granted)
            ForEach(GuidedPermission.allCases, id: \.rawValue) { permission in
                permissionRow(permission, isGranted: granted.contains(permission))
            }
        } header: {
            SettingsSectionHeader("macOS permissions", .permissions, model)
        } footer: {
            VStack(alignment: .leading, spacing: 8) {
                SettingsSectionFooter(GuidedPermissionPlan.relaunchNote)
                Button("Already turned it on? Relaunch Softmax") { model.relaunchAfterPermissions() }
                    .nativePermissionButton("settings.permissions.relaunch", label: "Relaunch Softmax", model: model)
                SettingsSectionFooter("Audio is captured only while push-to-talk is listening (maximum 120 seconds). A selected cloud voice streams that audio while push-to-talk is listening and commits the turn when listening stops. Prewarming connects the provider but never opens the microphone.")
            }
        }
        Section("Screen awareness") {
            ScreenAwarenessSettings(adapter: model.screenAdapter, permitsPermissionRequests: !model.testing,
                registry: model.appControls, failure: model.appControlFailure, refreshPermissions: model.refreshPermissions)
            ScreenContextSettings(model: model)
        }
        ComputerUseSettings(plugins: model.plugins, registry: model.appControls, failure: model.appControlFailure,
            permitsPermissionRequests: !model.testing, openPrivacy: { model.openPrivacy($0) })
    }

    @ViewBuilder private func summaryRow(granted: Set<GuidedPermission>) -> some View {
        let total = GuidedPermission.allCases.count
        if granted.count == total {
            SettingsRow(title: "All Permissions Granted",
                subtitle: "Screen awareness and automation remain separate opt-ins.") {
                StatusPill(title: "\(total) of \(total)", tone: .good)
            }
        } else {
            SettingsRow(title: "\(granted.count) of \(total) permissions granted",
                subtitle: "Screen awareness and automation remain separate opt-ins.") {
                Button("Grant Missing Permissions") {
                    Task { await model.requestSettingsPermissions() }
                }
                .buttonStyle(.borderedProminent)
                .tint(Color(red: 0.25, green: 0.20, blue: 0.65))
                .foregroundStyle(.white)
                .disabled(model.requestingSettingsPermissions)
                .nativePermissionButton("settings.permissions.grant_all", label: "Grant Missing Permissions", model: model)
            }
        }
    }

    private func symbol(_ permission: GuidedPermission) -> String {
        switch permission {
        case .microphone: "mic.fill"
        case .inputMonitoring: "keyboard"
        case .accessibility: "accessibility"
        case .screenRecording: "rectangle.dashed.badge.record"
        }
    }

    private func permissionRow(_ permission: GuidedPermission, isGranted: Bool) -> some View {
        HStack(spacing: 10) {
            Image(systemName: symbol(permission))
                .frame(width: 22)
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)
            SettingsRow(title: permission.title, subtitle: subtitle(permission)) {
                HStack(spacing: 10) {
                    StatusPill(title: isGranted ? "Granted" : "Not Granted", tone: isGranted ? .good : .attention)
                    if !isGranted { enableButton(permission) }
                }
            }
        }
    }

    /// One line of explanation per row; microphone guidance replaces it only
    /// while macOS reports a state the user must act on.
    private func subtitle(_ permission: GuidedPermission) -> String {
        if permission == .microphone, let guidance = model.permissions.microphone.microphoneGuidance {
            return guidance
        }
        return permission.explanation
    }

    @ViewBuilder private func enableButton(_ permission: GuidedPermission) -> some View {
        switch permission {
        case .microphone:
            if model.permissions.microphone == .notDetermined {
                CogletAsyncButton("Enable…", id: "settings.audio.allow_microphone",
                    registry: model.appControls, window: "settings", route: "privacy", sensitive: true,
                    failure: model.appControlFailure) { context in try await model.requestMicrophone(context: context) }
                    .disabled(model.requestingSettingsPermissions)
            } else {
                CogletButton("Enable…", id: "settings.privacy.microphone_settings",
                    registry: model.appControls, window: "settings", route: "privacy", sensitive: true,
                    adapterSynchronous: false,
                    failure: model.appControlFailure) { model.openPrivacy(permission.privacyPane) }
            }
        case .inputMonitoring:
            Button("Enable…") { model.openPrivacy(permission.privacyPane) }
                .nativePermissionButton("settings.connectedapps.macos.input_monitoring_settings",
                    label: "Input Monitoring Settings", model: model)
        case .accessibility:
            Button("Enable…") { model.openPrivacy(permission.privacyPane) }
                .nativePermissionButton("settings.connectedapps.macos.accessibility_settings",
                    label: "Accessibility Settings", model: model)
        case .screenRecording:
            Button("Enable…") { model.openPrivacy(permission.privacyPane) }
                .nativePermissionButton("settings.permissions.screen_recording_settings",
                    label: "Screen Recording Settings", model: model)
        }
    }
}

@MainActor private extension View {
    func nativePermissionButton(_ id: String, label: String, model: ShellModel) -> some View {
        localOnlySetting(id: id, registry: model.appControls, route: "privacy", label: label,
            failure: model.appControlFailure)
    }
}

@MainActor extension AppDelegate {
    func restorePermissionSetup() {
        guard !model.testing, UserDefaults.standard.bool(forKey: "permissions.reopenSettings") else { return }
        model.onboardingStep = UserDefaults.standard.integer(forKey: "permissions.onboardingStep")
        UserDefaults.standard.removeObject(forKey: "permissions.reopenSettings")
        UserDefaults.standard.removeObject(forKey: "permissions.onboardingStep")
        showSettings(tab: .permissions)
    }
}

@MainActor extension ShellModel {
    /// Reconcile live TCC on every completed-onboarding launch, not a persisted
    /// permission checklist: upgrades and TCC resets can invalidate old grants.
    /// The same guided plan includes newly added permissions automatically.
    func recoverPermissionsOnLaunch() async {
        guard !headlessRoomHost else { return }
        await PermissionLaunchRecovery.run(testing: testing, onboardingComplete: machine.state != .onboarding,
            skipped: guidedPermissions.declined, refresh: {
                self.refreshPermissions()
                let granted = self.guidedPermissions.granted(self)
                self.guidedPermissions.forgetDeclined(granted: granted)
                return granted
            }, start: { await self.requestSettingsPermissions(skipping: self.guidedPermissions.declined) })
    }

    func requestInputMonitoring() {
        guard !testing else { return }
        _ = CGRequestListenEventAccess()
        refreshPermissions()
    }

    /// Request OS consent without changing capture or automation policy.
    func requestSettingsPermissions(skipping skipped: Set<GuidedPermission> = []) async {
        guard !testing, !requestingSettingsPermissions else { return }
        requestingSettingsPermissions = true
        defer { requestingSettingsPermissions = false }
        await guidedPermissions.start(model: self, skipping: skipped)
    }

    func relaunchAfterPermissions() {
        guard !testing else { return }
        // Wait for ordinary AppKit termination (including runtime ledger close)
        // before reopening; never overlap two runtime owners.
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = ["-c", "while kill -0 \(ProcessInfo.processInfo.processIdentifier) 2>/dev/null; do sleep 0.2; done; /usr/bin/open -n \"$1\"", "softmax-relaunch", Bundle.main.bundleURL.path]
        do {
            try process.run()
            UserDefaults.standard.set(true, forKey: "permissions.reopenSettings")
            UserDefaults.standard.set(onboardingStep, forKey: "permissions.onboardingStep")
            guidedPermissions.stop()
            NSApp.terminate(nil)
        } catch { message = "Could not relaunch Softmax. Quit and reopen it to apply permissions." }
    }
}

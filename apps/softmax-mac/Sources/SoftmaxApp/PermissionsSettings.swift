import AppKit
import ApplicationServices
import SwiftUI
import SoftmaxAppSurface

struct PermissionsSettings: View {
    @ObservedObject var model: ShellModel

    var body: some View {
        Section("macOS permissions") {
            Text("Review access in macOS. Screen awareness and automation remain separate opt-ins.")
            Button("Grant All Permissions") {
                Task { await model.requestSettingsPermissions() }
            }
            .buttonStyle(.borderedProminent)
            .disabled(model.requestingSettingsPermissions)
            .nativePermissionButton("settings.permissions.grant_all", label: "Grant All Permissions", model: model)

            LabeledContent("Microphone") {
                Text(model.permissions.microphone.rawValue)
                CogletButton("Microphone Settings", id: "settings.privacy.microphone_settings",
                    registry: model.appControls, window: "settings", route: "privacy", sensitive: true,
                    adapterSynchronous: false,
                    failure: model.appControlFailure) { model.openPrivacy("Privacy_Microphone") }
            }
            if let guidance = model.permissions.microphone.microphoneGuidance {
                Text(guidance).modifier(SettingsRowText(isError: true)).modifier(SoftmaxErrorText()).fixedSize(horizontal: false, vertical: true)
            }
            if model.permissions.microphone == .notDetermined {
                CogletAsyncButton("Allow Microphone", id: "settings.audio.allow_microphone",
                    registry: model.appControls, window: "settings", route: "privacy", sensitive: true,
                    failure: model.appControlFailure) { context in try await model.requestMicrophone(context: context) }
                    .disabled(model.requestingSettingsPermissions)
            }
            LabeledContent("Input Monitoring") {
                Text(model.permissions.inputMonitoring.rawValue)
                Button("Input Monitoring Settings") { model.openPrivacy("Privacy_ListenEvent") }
                    .nativePermissionButton("settings.connectedapps.macos.input_monitoring_settings",
                        label: "Input Monitoring Settings", model: model)
            }
            LabeledContent {
                Text(model.settingsConsent.accessibility)
                Button("Accessibility Settings") { model.openPrivacy("Privacy_Accessibility") }
                    .nativePermissionButton("settings.connectedapps.macos.accessibility_settings",
                        label: "Accessibility Settings", model: model)
            } label: {
                // Form's native label style overrides inherited typography and ink.
                // Use the same explicit leaf treatment as the audited row copy.
                Text("Accessibility").modifier(SettingsRowText())
            }
            LabeledContent("Screen Recording") {
                Text(model.settingsConsent.screenRecording)
                Button("Screen Recording Settings") { model.openPrivacy("Privacy_ScreenCapture") }
                    .nativePermissionButton("settings.permissions.screen_recording_settings",
                        label: "Screen Recording Settings", model: model)
            }

            CogletButton("Refresh Permissions", id: "settings.privacy.refresh_permissions",
                registry: model.appControls, window: "settings", route: "privacy",
                failure: model.appControlFailure) { model.refreshPermissions() }
        }
        Section("Screen awareness") {
            ScreenAwarenessSettings(adapter: model.screenAdapter, permitsPermissionRequests: !model.testing,
                registry: model.appControls, failure: model.appControlFailure, refreshPermissions: model.refreshPermissions)
        }
        Section("Voice privacy") {
            Text("Audio is captured only while push-to-talk is listening (maximum 120 seconds). A selected cloud voice streams that audio while push-to-talk is listening and commits the turn when listening stops. Prewarming connects the provider but never opens the microphone.").modifier(SettingsRowText())
        }
    }
}

@MainActor private extension View {
    func nativePermissionButton(_ id: String, label: String, model: ShellModel) -> some View {
        coglet(id: id, registry: model.appControls, window: "settings", route: "privacy",
            role: "button", label: label, sensitive: true, verbs: ["press"],
            value: { .map([.init("kind", .text("redacted"))]) }, failure: model.appControlFailure,
            invoke: { _ in throw ControlRegistryFailure.unsupported })
    }
}

@MainActor extension ShellModel {
    /// Request OS consent without changing capture or automation policy.
    func requestSettingsPermissions() async {
        guard !testing, !requestingSettingsPermissions else { return }
        requestingSettingsPermissions = true
        defer { requestingSettingsPermissions = false }
        await requestMicrophone()
        if !CGPreflightListenEventAccess() { requestInputMonitoring() }
        if !AXIsProcessTrusted() {
            let options = ["AXTrustedCheckOptionPrompt": true] as CFDictionary
            _ = AXIsProcessTrustedWithOptions(options)
        }
        let screenPermission = LiveScreenRecordingPermissionProvider()
        if !screenPermission.hasPermission() { _ = screenPermission.requestPermission() }
        refreshPermissions()
    }
}

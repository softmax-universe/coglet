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

    var body: some View {
        Section("macOS permissions") {
            Text("Review access in macOS. Screen awareness and automation remain separate opt-ins.")
            Button("Grant All Permissions") {
                Task { await model.requestSettingsPermissions() }
            }
            .buttonStyle(.borderedProminent)
            .tint(Color(red: 0.25, green: 0.20, blue: 0.65))
            .foregroundStyle(.white)
            .disabled(model.requestingSettingsPermissions)
            .nativePermissionButton("settings.permissions.grant_all", label: "Grant All Permissions", model: model)

            LabeledContent {
                Text(model.permissions.microphone.displayLabel)
                CogletButton("Microphone Settings", id: "settings.privacy.microphone_settings",
                    registry: model.appControls, window: "settings", route: "privacy", sensitive: true,
                    adapterSynchronous: false,
                    failure: model.appControlFailure) { model.openPrivacy("Privacy_Microphone") }
            } label: {
                Text("Microphone").modifier(SettingsBodyText())
            }
            if let guidance = model.permissions.microphone.microphoneGuidance {
                Text(guidance).modifier(SettingsRowText()).fixedSize(horizontal: false, vertical: true)
            }
            if model.permissions.microphone == .notDetermined {
                CogletAsyncButton("Allow Microphone", id: "settings.audio.allow_microphone",
                    registry: model.appControls, window: "settings", route: "privacy", sensitive: true,
                    failure: model.appControlFailure) { context in try await model.requestMicrophone(context: context) }
                    .disabled(model.requestingSettingsPermissions)
            }
            LabeledContent {
                Text(model.permissions.inputMonitoring.displayLabel)
                Button("Input Monitoring Settings") { model.openPrivacy("Privacy_ListenEvent") }
                    .nativePermissionButton("settings.connectedapps.macos.input_monitoring_settings",
                        label: "Input Monitoring Settings", model: model)
            } label: {
                Text("Input Monitoring").modifier(SettingsBodyText())
            }
            LabeledContent {
                Text((PermissionStatus(rawValue: model.settingsConsent.accessibility) ?? .unknown).displayLabel)
                Button("Accessibility Settings") { model.openPrivacy("Privacy_Accessibility") }
                    .nativePermissionButton("settings.connectedapps.macos.accessibility_settings",
                        label: "Accessibility Settings", model: model)
            } label: {
                Text("Accessibility").modifier(SettingsBodyText())
            }
            LabeledContent {
                Text((PermissionStatus(rawValue: model.settingsConsent.screenRecording) ?? .unknown).displayLabel)
                Button("Screen Recording Settings") { model.openPrivacy("Privacy_ScreenCapture") }
                    .nativePermissionButton("settings.permissions.screen_recording_settings",
                        label: "Screen Recording Settings", model: model)
            } label: {
                Text("Screen Recording").modifier(SettingsBodyText())
            }

            ForEach(GuidedPermission.allCases, id: \.rawValue) { permission in
                Text("\(permission.title): \(permission.explanation)").modifier(SettingsRowText())
            }
            Text(GuidedPermissionPlan.relaunchNote).modifier(SettingsRowText())
            Button("Already turned it on? Relaunch Softmax") { model.relaunchAfterPermissions() }
                .nativePermissionButton("settings.permissions.relaunch", label: "Relaunch Softmax", model: model)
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
        await PermissionLaunchRecovery.run(testing: testing, onboardingComplete: machine.state != .onboarding,
            refresh: {
                self.refreshPermissions()
                return self.guidedPermissions.granted(self)
            }, start: { await self.requestSettingsPermissions() })
    }

    func requestInputMonitoring() {
        guard !testing else { return }
        _ = CGRequestListenEventAccess()
        refreshPermissions()
    }

    /// Request OS consent without changing capture or automation policy.
    func requestSettingsPermissions() async {
        guard !testing, !requestingSettingsPermissions else { return }
        requestingSettingsPermissions = true
        defer { requestingSettingsPermissions = false }
        await guidedPermissions.start(model: self)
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

"""Portable wiring guards; native CI qualifies Swift and renders the UI."""
from pathlib import Path
import unittest

APP = Path(__file__).resolve().parents[2] / "Sources/SoftmaxApp"


class GuidedPermissionsTests(unittest.TestCase):
    def test_status_views_never_render_raw_permission_cases(self):
        for file in ("PermissionsSettings.swift", "Windows.swift", "OrbOverlay.swift"):
            source = (APP / file).read_text()
            self.assertNotIn("permissions.microphone.rawValue", source)
            self.assertNotIn("permissions.inputMonitoring.rawValue", source)
        source = (APP / "PermissionsSettings.swift").read_text()
        self.assertIn("PermissionStatus(rawValue: model.settingsConsent.accessibility)", source)
        self.assertIn("PermissionStatus(rawValue: model.settingsConsent.screenRecording)", source)
        self.assertNotIn('Text(model.settingsConsent.', source)

    def test_guided_poll_and_focus_refresh_are_bounded_to_user_setup(self):
        source = (APP / "GuidedPermissions.swift").read_text()
        self.assertIn("guard !model.testing, !active", source)
        self.assertIn("guard active, generation == session else { return }", source)
        self.assertIn("active = false", source)
        self.assertIn("generation += 1", source)
        self.assertIn("Task.sleep(for: .milliseconds(500))", source)
        self.assertIn("NSApplication.didBecomeActiveNotification", source)
        self.assertIn("polling?.cancel()", source)
        self.assertIn("GuidedPermissionPlan.next(granted: granted(model), skipped: skipped)", source)
        self.assertIn("NSApp.activate(ignoringOtherApps: true)", source)
        self.assertIn(".nonactivatingPanel", source)
        for text in ('Button("Skip")', 'Button("Stop")', 'Button("Reveal in Finder")',
                     'step.supportsDragToSettings', 'NSItemProvider(object: Bundle.main.bundleURL as NSURL)'):
            self.assertIn(text, source)
        for forbidden in ("setCaptureEnabled", "requestUserOptInPermission", "stepEnabled", "templateEnabled"):
            self.assertNotIn(forbidden, source)

    def test_completed_onboarding_launch_reconciles_live_permissions(self):
        source = (APP / "SoftmaxApp.swift").read_text()
        launch = source.split("func applicationDidFinishLaunching", 1)[1].split("func applicationDidBecomeActive", 1)[0]
        self.assertIn("if model.state == .onboarding { showOnboarding() }", launch)
        self.assertIn("await self?.model.recoverPermissionsOnLaunch()", launch)
        recovery = (APP / "PermissionsSettings.swift").read_text().split("func recoverPermissionsOnLaunch()", 1)[1].split("func requestInputMonitoring", 1)[0]
        self.assertIn("testing: testing", recovery)
        self.assertIn("onboardingComplete: machine.state != .onboarding", recovery)
        self.assertLess(recovery.index("self.refreshPermissions()"), recovery.index("self.guidedPermissions.granted(self)"))
        self.assertIn("await self.requestSettingsPermissions()", recovery)
        plan = (APP.parent / "SoftmaxCore/PermissionLaunchRecovery.swift").read_text()
        self.assertLess(plan.index("guard !testing, onboardingComplete"), plan.index("let granted = refresh()"))
        self.assertLess(plan.index("let granted = refresh()"), plan.index("await start()"))

    def test_native_requests_precede_revealing_settings(self):
        source = (APP / "PrivacySettings.swift").read_text()
        self.assertIn("AXIsProcessTrustedWithOptions", source)
        self.assertIn("CGRequestScreenCaptureAccess()", source)
        self.assertLess(source.index("CGRequestScreenCaptureAccess()"), source.rindex("openSettings(url)"))
        self.assertIn("InputMonitoringSettings.open", source)
        self.assertIn("_ = CGRequestListenEventAccess()", (APP / "PermissionsSettings.swift").read_text())

    def test_primary_white_ink_has_aa_contrast(self):
        # Explicit sRGB fill used by the primary permission button.
        def linear(c):
            return c / 12.92 if c <= .04045 else ((c + .055) / 1.055) ** 2.4
        luminance = sum(w * linear(c) for w, c in zip((.2126, .7152, .0722), (.25, .20, .65)))
        self.assertGreaterEqual(1.05 / (luminance + .05), 4.5)
        source = (APP / "PermissionsSettings.swift").read_text()
        self.assertIn("Color(red: 0.25, green: 0.20, blue: 0.65)", source)
        self.assertIn(".foregroundStyle(.white)", source)

    def test_command_selection_targets_current_permission_action(self):
        source = (APP.parent.parent / "Tests/SoftmaxUITests/SoftmaxUITests.swift").read_text()
        command_test = source.split("func testCommandSelectionStaysVisible", 1)[1].split("func testSettingsFocusedSearch", 1)[0]
        self.assertNotIn('buttons["Refresh Permissions"]', command_test)
        self.assertIn('buttons["Grant All Permissions"]', command_test)

    def test_permissions_body_uses_native_form_rows(self):
        source = (APP / "ScreenAwarenessSettings.swift").read_text()
        self.assertIn("Group {", source)
        self.assertNotIn("VStack", source)
        self.assertNotIn("SettingsRowText()", source)
        self.assertIn(".modifier(SettingsBodyText())", source)
        self.assertIn(".softmaxFont(SoftmaxDesignTokens.fontBody)", source)
        self.assertNotIn(".foregroundStyle(.primary)", source)
        body = (APP / "SettingsRowText.swift").read_text().split("struct SettingsBodyText", 1)[1]
        self.assertIn(".font(.system(size: SoftmaxDesignTokens.fontBody * scale, weight: .medium))", body)
        self.assertNotIn(".semibold", body)
        self.assertNotIn(".background(", body)
        # Each policy statement is a readable native body row, not one dense paragraph.
        self.assertIn('Text("Allow on-demand screen capture until the runtime session ends.")', source)
        self.assertIn('Text("Softmax and its overlays are excluded. Disabling clears cached frames.")', source)
        self.assertIn('Text("After restarting the runtime or relaunching Softmax, enable again here.")', source)
        self.assertNotIn(".listRowBackground", body)
        permissions = (APP / "PermissionsSettings.swift").read_text()
        self.assertIn("Text(guidance).modifier(SettingsRowText())", permissions)

    def test_relaunch_note_is_concise_and_names_restart_permissions(self):
        source = (APP.parent / "SoftmaxCore/Permissions.swift").read_text()
        note = source.split("public static let relaunchNote =", 1)[1].split('"', 2)[1]
        self.assertLessEqual(len(note), 65)
        for word in ("Input Monitoring", "Screen Recording", "relaunch"):
            self.assertIn(word.lower(), note.lower())

    def test_relaunch_waits_for_old_process_and_preserves_settings(self):
        source = (APP / "PermissionsSettings.swift").read_text()
        self.assertIn("while kill -0", source)
        self.assertIn("NSApp.terminate(nil)", source)
        self.assertIn('forKey: "permissions.reopenSettings"', source)
        self.assertIn('removeObject(forKey: "permissions.reopenSettings")', source)
        self.assertIn('model.onboardingStep = UserDefaults.standard.integer', source)


if __name__ == "__main__":
    unittest.main()

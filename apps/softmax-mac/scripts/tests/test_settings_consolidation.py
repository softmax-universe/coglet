"""Portable regression checks for native Settings wiring."""
import re
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
APP = ROOT / "Sources/SoftmaxApp"


class SettingsConsolidationTests(unittest.TestCase):
    def test_grouped_form_and_closed_route_catalog_agree(self):
        source = (APP / "Windows.swift").read_text()
        tabs, settings = source.split("struct SettingsView: View", 1)
        routes = re.findall(r'case \.(\w+): "(\w+)"', tabs.split("var keywords", 1)[0])
        self.assertEqual(routes, [("general", "general"), ("voice", "hotkey"),
                                  ("permissions", "privacy"), ("connections", "connectedapps")])
        cddl = (ROOT / "Surface/softmax-app.cddl").read_text()
        definition = re.search(r"^app-settings-route = (.+)$", cddl, re.M)[1]
        aliases = re.findall(r'case ([^:\n]+): self = \.(\w+)', tabs)
        self.assertEqual({case: re.findall(r'"(\w+)"', values) for values, case in aliases}, {
            "general": ["general", "updates"],
            "voice": ["hotkey", "audio"],
            "permissions": ["privacy"],
            "connections": ["hub", "coglets", "connectedapps"],
        })
        self.assertCountEqual(
            re.findall(r'"(\w+)"', definition),
            [route for values, _ in aliases for route in re.findall(r'"(\w+)"', values)],
        )
        self.assertIn("Form {", settings)
        self.assertIn(".formStyle(.grouped)", settings)
        self.assertIn(".listRowBackground(scheme == .dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface)", settings)
        self.assertIn(".id(model.selectedTab)", settings)
        for section in ("Startup", "Appearance", "Updates", "Shortcuts", "Audio", "Hub pairing", "Connected Apps", "MCP", "Advanced"):
            self.assertIn(f'Section("{section}")', settings)

    def test_grouped_explanatory_copy_uses_scaled_strong_leaf_type(self):
        source = (APP / "SettingsRowText.swift").read_text()
        self.assertIn("if grouped {", source)
        self.assertIn(".font(.system(size: 18 * scale, weight: .semibold))", source)
        self.assertNotIn(".background(", source)
        settings = (APP / "Windows.swift").read_text()
        self.assertIn('Text("Click the orb for chat, right-click for voice, or drag it to a screen edge.").modifier(SettingsRowText())', settings)

    def test_permission_actions_have_one_owner_and_keep_moved_ids(self):
        settings = (APP / "Windows.swift").read_text().split("struct LoginItemControls", 1)[0]
        permissions = (APP / "PermissionsSettings.swift").read_text()
        automation = (APP / "Automation/MacOSAutomationSettings.swift").read_text()
        self.assertNotIn("MicrophoneControls(", settings)
        self.assertNotIn("openPrivacy(", settings + automation)
        for label, identity in (
            ("Input Monitoring Settings", "settings.connectedapps.macos.input_monitoring_settings"),
            ("Accessibility Settings", "settings.connectedapps.macos.accessibility_settings"),
            ("Grant All Permissions", "settings.permissions.grant_all"),
        ):
            self.assertEqual(permissions.count(f'Button("{label}")'), 1)
            self.assertIn(f'.nativePermissionButton("{identity}"', permissions)
            self.assertNotIn(identity, automation)
        helper = permissions.split("func nativePermissionButton", 1)[1].split("extension ShellModel", 1)[0]
        self.assertIn('route: "privacy"', helper)
        self.assertIn('sensitive: true', helper)
        self.assertIn('throw ControlRegistryFailure.unsupported', helper)

    def test_accessibility_permission_label_uses_explicit_audited_leaf_style(self):
        source = (APP / "PermissionsSettings.swift").read_text()
        self.assertIn('Text("Accessibility").modifier(SettingsRowText())', source)

    def test_grant_all_only_requests_os_consent_after_testing_guard(self):
        source = (APP / "PermissionsSettings.swift").read_text()
        self.assertEqual(source.count("await model.requestSettingsPermissions()"), 1)
        command = source.split("func requestSettingsPermissions() async {", 1)[1]
        guard = command.index("guard !testing, !requestingSettingsPermissions else { return }")
        for effect in ("await requestMicrophone()", "requestInputMonitoring()",
                       "AXIsProcessTrustedWithOptions(options)", "screenPermission.requestPermission()"):
            self.assertLess(guard, command.index(effect))
        for mutation in ("requestUserOptInPermission", "setCaptureEnabled", "screenAdapter",
                         "MacOSAutomationAllowlist", "stepEnabled", "templateEnabled", "UserDefaults"):
            self.assertNotIn(mutation, command)

    def test_moved_settings_and_collapsible_diagnostics_keep_control_ids(self):
        adapter = (ROOT / "Surface/Sources/SoftmaxAppSurface/AppSurfaceAdapter.swift").read_text()
        for identity in ("settings.hotkey.toggle_mode", "settings.audio.sound_cues"):
            self.assertIn(f'id: "{identity}", route: "hotkey"', adapter)
        for file, route in (("Updates.swift", "general"), ("HubSettings.swift", "connectedapps"),
                            ("BrowserSettingsView.swift", "connectedapps"), ("RuntimeSettings.swift", "connectedapps"),
                            ("ScreenAwarenessSettings.swift", "privacy")):
            self.assertRegex((APP / file).read_text(), rf'route\s*[:=]\s*"{route}"')
        runtime = (APP / "RuntimeSettings.swift").read_text()
        self.assertIn("@State private var expanded = false", runtime)
        self.assertRegex(runtime, r'Button \{\s+expanded.toggle\(\)')
        self.assertIn('.coglet(id: "settings.connections.runtime_diagnostics"', runtime)
        self.assertIn('role: "disclosure"', runtime)
        self.assertIn("if expanded { diagnostics }", runtime)
        self.assertIn('id: "restartRuntime"', runtime)
        self.assertIn('id: "settings.coglets.open_logs"', runtime)


if __name__ == "__main__":
    unittest.main()

"""Portable wiring guards; native adapter tests qualify capture/revocation.

These assertions do not claim macOS consent, signed-helper or live E2E proof.
"""
from pathlib import Path
import re
import unittest

APP = Path(__file__).resolve().parents[2] / "Sources/SoftmaxApp"


class ScreenAwarenessSettingsTests(unittest.TestCase):
    def test_explicit_session_local_opt_in_is_wired_to_shared_adapter(self):
        view = (APP / "ScreenAwarenessSettings.swift").read_text()
        shell = (APP / "ShellModel.swift").read_text() + (APP / "SoftmaxApp.swift").read_text()
        settings = (APP / "PermissionsSettings.swift").read_text()
        self.assertIn("lazy var screenAdapter = ScreenCaptureAdapter()", shell)
        self.assertIn("ScreenSurfaceOwner(adapter: model.screenAdapter)", shell)
        self.assertIn("ScreenAwarenessSettings(adapter: model.screenAdapter", settings)
        self.assertIn("permitsPermissionRequests: !model.testing", settings)
        self.assertNotIn("@State private var enabled", view)
        self.assertIn("await adapter.requestUserOptInPermission()", view)
        self.assertIn("await adapter.setCaptureEnabled(false)", view)
        self.assertNotIn("UserDefaults", view)
        self.assertEqual(view.count("guard permitsPermissionRequests"), 1)
        self.assertLess(view.index("guard permitsPermissionRequests"), view.index("requestUserOptInPermission()"))
        self.assertNotIn(".task {", view)
        # Switch state is observed from the adapter, so teardown flips it off.
        self.assertIn("captureEnabledUpdates()", view)
        self.assertIn(".task(id: ObjectIdentifier(adapter))", view)
        self.assertIn("Allow on-demand screen capture", view)
        adapter = (APP / "Screen/ScreenCaptureAdapter.swift").read_text()
        self.assertIn("didSet { if oldValue != captureEnabled { publishCaptureEnabled() } }", adapter)

    def test_local_switch_keeps_remote_boundary_and_native_press(self):
        surface = (APP.parent.parent / "Surface/Sources/SoftmaxAppSurface/SwiftUIRegistration.swift").read_text()
        for name in ("ScreenAwarenessSettings.swift", "Automation/MacOSAutomationSettings.swift"):
            view = (APP / name).read_text()
            self.assertIn("LocalSettingsSwitch(", view)
            self.assertIn("localOnlySetting(", view)
        self.assertIn("public struct LocalSettingsSwitch", surface)
        self.assertIn("override func accessibilityPerformPress()", surface)

    def test_switches_with_a_hidden_label_have_a_native_press(self):
        """SwiftUI's own switch has no press for assistive tools once its label is hidden.

        This catches only the plain form early. The native accessibility audit is the real check."""
        for path in APP.rglob("*.swift"):
            if path.name == "ContrastCalibration.swift":
                continue
            for tail in re.split(r"(?<!\w)Toggle\(", path.read_text())[1:]:
                statement = re.split(r"\n\s*\n|\n\s*}", tail)[0]
                self.assertNotIn(".labelsHidden()", statement, path.name)

    def test_overlay_team_readback_requests_signing_information(self):
        source = (APP / "Overlay/OverlayWorkerSupervisor.swift").read_text()
        self.assertIn("SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &info)", source)
        self.assertNotIn("SecCodeCopySigningInformation(staticCode, [], &info)", source)


if __name__ == "__main__":
    unittest.main()

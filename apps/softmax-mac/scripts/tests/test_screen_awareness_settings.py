"""Portable wiring guards; native adapter tests qualify capture/revocation.

These assertions do not claim macOS consent, signed-helper or live E2E proof.
"""
from pathlib import Path
import unittest

APP = Path(__file__).resolve().parents[2] / "Sources/SoftmaxApp"


class ScreenAwarenessSettingsTests(unittest.TestCase):
    def test_explicit_session_local_opt_in_is_wired_to_shared_adapter(self):
        view = (APP / "ScreenAwarenessSettings.swift").read_text()
        shell = (APP / "SoftmaxApp.swift").read_text()
        settings = (APP / "PermissionsSettings.swift").read_text()
        self.assertIn("lazy var screenAdapter = ScreenCaptureAdapter()", shell)
        self.assertIn("ScreenSurfaceOwner(adapter: model.screenAdapter)", shell)
        self.assertIn("ScreenAwarenessSettings(adapter: model.screenAdapter", settings)
        self.assertIn("permitsPermissionRequests: !model.testing", settings)
        self.assertNotIn("@State private var enabled", view)
        self.assertIn("await adapter.requestUserOptInPermission()", view)
        self.assertIn("await adapter.setCaptureEnabled(false)", view)
        self.assertNotIn("UserDefaults", view)
        self.assertEqual(view.count("guard permitsPermissionRequests"), 2)
        self.assertLess(view.index("guard permitsPermissionRequests"), view.index("requestUserOptInPermission()"))
        self.assertNotIn(".task {", view)
        self.assertIn("until the runtime session ends", view)
        self.assertIn("after a runtime restart or relaunch, enable again here", view)

    def test_guest_control_cannot_opt_in_even_with_approval(self):
        view = (APP / "ScreenAwarenessSettings.swift").read_text()
        registration = view.split("func nativeScreenSetting", 1)[1]
        self.assertIn('id: "settings.privacy.screen_awareness.enable"', view)
        self.assertIn('id: "settings.privacy.screen_awareness.disable"', view)
        self.assertIn("sensitive: true", registration)
        self.assertIn('"redacted"', registration)
        self.assertIn("invoke: { _ in throw ControlRegistryFailure.unsupported }", registration)
        self.assertNotIn("requestUserOptInPermission", registration)

    def test_overlay_team_readback_requests_signing_information(self):
        source = (APP / "Overlay/OverlayWorkerSupervisor.swift").read_text()
        self.assertIn("SecCodeCopySigningInformation(staticCode, SecCSFlags(rawValue: kSecCSSigningInformation), &info)", source)
        self.assertNotIn("SecCodeCopySigningInformation(staticCode, [], &info)", source)


if __name__ == "__main__":
    unittest.main()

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
        settings = (APP / "Windows.swift").read_text()
        self.assertIn("lazy var screenAdapter = ScreenCaptureAdapter()", shell)
        self.assertIn("ScreenSurfaceOwner(adapter: model.screenAdapter)", shell)
        self.assertIn("ScreenAwarenessSettings(adapter: model.screenAdapter", settings)
        self.assertIn("permitsPermissionRequests: !model.testing", settings)
        self.assertIn("@State private var enabled = false", view)
        self.assertIn("await adapter.requestUserOptInPermission()", view)
        self.assertIn("await adapter.setCaptureEnabled(false)", view)
        self.assertNotIn("UserDefaults", view)
        self.assertLess(view.index("guard permitsPermissionRequests"), view.index("requestUserOptInPermission()"))
        task = view.split(".task {", 1)[1]
        self.assertIn("adapter.isCaptureEnabled()", task)
        self.assertNotIn("requestUserOptInPermission", task)

    def test_guest_control_cannot_opt_in_even_with_approval(self):
        view = (APP / "ScreenAwarenessSettings.swift").read_text()
        registration = view.split('.coglet(id: "settings.privacy.screen_awareness"', 1)[1]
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

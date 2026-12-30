"""Contract checks for one-active-face presence-only origin allowlist."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC_PATH = ROOT / "spec/capabilities/browser-mcp-macos.md"

EXPECTED_PRESENCE_ORIGINS = [
    "https://cogora.nexus.softmax.com",
    "https://cogent.softmax.com",
    "https://vulcan.nexus.softmax.com",
]


class BrowserPresenceOriginsContractTests(unittest.TestCase):
    """Verify presence-only discovery origins stay explicit and separated from page/action access."""

    def setUp(self):
        self.text = SPEC_PATH.read_text()

    def _section(self, heading: str, next_heading: str) -> str:
        start = self.text.index(heading)
        end = self.text.index(next_heading, start + len(heading))
        return self.text[start:end]

    def test_presence_only_origins_are_exact_and_non_wildcard(self):
        presence = self._section("- **One active face (ADR-0072):**", "- **Acting on cogent.softmax.com (ADR-0072):**")
        origins = re.findall(r"`(https?://[^`]+)`", presence)
        self.assertEqual(set(origins), set(EXPECTED_PRESENCE_ORIGINS))
        self.assertIn("only those three exact HTTPS origins", presence)
        self.assertIn("no wildcards", presence)
        for origin in origins:
            self.assertNotIn("*", origin)

    def test_page_and_action_access_remains_cogent_only(self):
        acting = self._section("- **Acting on cogent.softmax.com (ADR-0072):**", "- **Babybear without the app:**")
        origins = re.findall(r"`(https?://[^`]+)`", acting)
        self.assertEqual(origins, ["https://cogent.softmax.com"])
        self.assertNotIn("cogora.nexus.softmax.com", acting)
        self.assertNotIn("vulcan.nexus.softmax.com", acting)


if __name__ == "__main__":
    unittest.main()

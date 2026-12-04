"""Source guards only; real native captures qualify layout and fixture pixels."""
from pathlib import Path
import unittest

APP = Path(__file__).resolve().parents[2] / "Sources/SoftmaxApp"


class SnapshotFixturePolicy(unittest.TestCase):
    def test_talk_toggle_is_pinned_read_only_in_child_arguments(self):
        source = (APP / "DesignSnapshots.swift").read_text()
        parent = source.split("guard let scaleIndex", 1)[1].split("let scaleGroup", 1)[0]
        self.assertIn('for key in ["-appearance", "-textScale", "-talkToggle"]', parent)
        self.assertIn('"-talkToggle", "NO", scaleFlag, scale', parent)
        self.assertNotIn("UserDefaults.standard.set", parent)
        self.assertNotIn("removePersistentDomain", parent)


if __name__ == "__main__":
    unittest.main()

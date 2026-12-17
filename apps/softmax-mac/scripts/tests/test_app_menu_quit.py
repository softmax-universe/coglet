"""Guard foreground app menu, activation policy, and Cmd+Q handling for product windows."""
from pathlib import Path
import unittest

APP = Path(__file__).resolve().parents[2] / "Sources/SoftmaxApp/SoftmaxApp.swift"


class AppMenuAndQuitTests(unittest.TestCase):
    def test_product_windows_present_app_menu_and_handle_cmd_q(self):
        source = APP.read_text()
        self.assertIn("updateActivationPolicy()", source)
        self.assertIn("hasProductWindow ? .regular : .accessory", source)
        self.assertIn("installMainMenu()", source)
        self.assertIn('title: "Quit Softmax", action: #selector(quitMenuItem), keyEquivalent: "q"', source)
        self.assertIn('if key == "q" { self.quit(); return nil }', source)
        self.assertIn('if key == "," { self.showSettings(); return nil }', source)


if __name__ == "__main__":
    unittest.main()

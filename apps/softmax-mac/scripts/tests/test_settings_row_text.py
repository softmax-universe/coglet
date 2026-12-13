"""Source scope guard; live native calibration supplies raster proof."""
from pathlib import Path
import unittest

APP = Path(__file__).resolve().parents[2] / "Sources/SoftmaxApp"

class SettingsRowTextTests(unittest.TestCase):
    def test_explicit_leaf_style_is_scaled_and_settings_only(self):
        style = (APP / "SettingsRowText.swift").read_text()
        self.assertIn("static let defaultValue = false", style)
        self.assertIn("if grouped {", style)
        self.assertIn("15 * scale", style)
        self.assertIn(": (scheme == .dark ? .white : .black)", style)
        self.assertIn("SoftmaxDesignTokens.Light.danger", style)
        self.assertIn(".environment(\\.groupedSettingsText, true)", (APP / "Windows.swift").read_text())

    def test_native_calibration_includes_grouped_production_leaf_style(self):
        source = (APP / "ContrastCalibration.swift").read_text()
        self.assertIn("Form {", source)
        self.assertIn(".formStyle(.grouped)", source)
        self.assertEqual(source.count(".modifier(SettingsRowText("), 2)
        self.assertIn(".modifier(SoftmaxErrorText())", source)

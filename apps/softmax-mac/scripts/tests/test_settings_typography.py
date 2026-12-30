"""Portable token/structure guards; native CI owns raster and AX contrast proof."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]
APP = ROOT / 'Sources/SoftmaxApp'


def luminance(rgb):
    def linear(c):
        c /= 255
        return c / 12.92 if c <= .04045 else ((c + .055) / 1.055) ** 2.4
    return sum(w * linear(c) for w, c in zip((.2126, .7152, .0722), rgb))


class SettingsTypographyTests(unittest.TestCase):
    def test_secondary_ink_aa_on_surface_and_footer_background(self):
        pairs = [((232, 235, 245), (26, 29, 43)),
                 ((232, 235, 245), (17, 19, 28)),
                 ((82, 88, 107), (255, 255, 255)),
                 ((82, 88, 107), (247, 248, 252))]
        for ink, surface in pairs:
            a, b = sorted((luminance(ink), luminance(surface)))
            with self.subTest(ink=ink, surface=surface):
                self.assertGreaterEqual((b + .05) / (a + .05), 4.5)
        source = (APP / 'SettingsRowText.swift').read_text()
        for channels in ('232/255', '235/255', '245/255', '82/255', '88/255', '107/255'):
            self.assertIn(channels, source)

    def test_compact_leaf_typography_and_reusable_inline_row(self):
        source = (APP / 'SettingsRowText.swift').read_text()
        self.assertNotIn('18 * scale', source)
        self.assertIn('labelSize: CGFloat = 14', source)
        self.assertIn('subtitleSize: CGFloat = 13', source)
        row = source.split('struct SettingsRow<', 1)[1].split('struct SettingsSectionFooter', 1)[0]
        for component in ('HStack', 'VStack', 'Text(title)', 'Text(subtitle)', 'control()'):
            self.assertIn(component, row)
        self.assertIn('static let secondaryWeight: Font.Weight = .semibold', source)
        self.assertIn('weight: SettingsTypography.secondaryWeight', row)
        self.assertNotIn('weight: .regular', source)
        self.assertIn('weight: .medium', row)
        self.assertIn('control()\n                .fixedSize(horizontal: true, vertical: false)', row)
        # Choosing by ideal width stacks every control that has a long subtitle.
        self.assertNotIn('ViewThatFits(', row)
        leaf = source.split('struct SettingsRowText:', 1)[1].split('struct SettingsBodyText:', 1)[0]
        self.assertNotIn('.white', leaf)
        self.assertNotIn('.black', leaf)
        self.assertIn('SettingsTypography.secondaryInk(scheme)', leaf)

    def test_calibration_uses_full_production_copy_in_both_appearances(self):
        source = (APP / 'SettingsRowText.swift').read_text()
        self.assertIn('never another cloud provider.', source)
        for name in ('Windows.swift', 'ContrastCalibration.swift'):
            self.assertIn('SettingsSectionFooter(SettingsTypography.voicePrivacyNotice)',
                          (APP / name).read_text())
        calibration = (APP / 'ContrastCalibration.swift').read_text()
        self.assertIn('subtitle: "Press to start, press again to stop."', calibration)
        self.assertIn('.preferredColorScheme(scheme)', calibration)
        self.assertIn('Text("Appearance").font(.body).foregroundStyle(.primary).accessibilityIdentifier("native-body-primary")', calibration)
        ui_test = (ROOT / 'Tests/SoftmaxUITests/SoftmaxUITests.swift').read_text()
        calibration_test = ui_test.split('func testContrastCalibration()', 1)[1].split('func testFacePanel', 1)[0]
        self.assertIn('for appearance in ["Light", "Dark"]', calibration_test)
        self.assertIn('window.scrollViews.firstMatch.frame.contains(footer.frame)', calibration_test)
        self.assertIn('performAccessibilityAudit(for: .contrast)', calibration_test)
        self.assertIn('return false', calibration_test)

    def test_browser_picture_disclosure_uses_shared_semibold_calibration(self):
        notice = (APP / 'BrowserPictureNotice.swift').read_text()
        self.assertIn('password pages, payment pages and sensitive sites.', notice)
        self.assertIn('.modifier(SettingsBodyText(weight: .semibold))', notice)
        self.assertIn('.fixedSize(horizontal: false, vertical: true)', notice)
        body = (APP / 'SettingsRowText.swift').read_text().split('struct SettingsBodyText:', 1)[1]
        self.assertIn('var weight: Font.Weight = .medium', body)
        self.assertIn('weight: weight', body)
        self.assertIn('SettingsTextPixelAlignment()', body)
        settings = (APP / 'BrowserSettingsView.swift').read_text()
        # Lower down, the native audit's scrolled viewport cuts the notice in half.
        self.assertLess(settings.index('BrowserPictureNotice()'),
                        settings.index('Let Softmax finish tasks in Chrome'))
        calibration = (APP / 'ContrastCalibration.swift').read_text()
        self.assertIn('BrowserPictureNotice()', calibration)
        self.assertIn('calibration-browser-picture', calibration)
        ui = (ROOT / 'Tests/SoftmaxUITests/SoftmaxUITests.swift').read_text()
        self.assertIn('window.scrollViews.firstMatch.frame.contains(picture.frame)', ui)
        settings_audit = ui.split('private func auditOnboardingAndSettings', 1)[1].split('private func resizeSettings', 1)[0]
        self.assertIn('reveal(picture, in: scroll)', settings_audit)
        self.assertIn('scroll.frame.contains(picture.frame)', settings_audit)
        self.assertIn('performAccessibilityAudit(for: .contrast)', settings_audit)

    def test_hands_free_is_catalogued_but_remains_local_only(self):
        source = (APP / 'HandsFreeSettings.swift').read_text()
        self.assertIn('SettingsRow(title: Self.title)', source)
        self.assertIn('LocalSettingsSwitch(Self.title, isOn: $enabled)', source)
        self.assertIn('settings.audio.hands_free', source)
        self.assertIn('.localOnlySetting(', source)
        self.assertIn('role: "toggle"', source)
        self.assertIn('.disabled(!available)', source)
        self.assertNotIn('CogletToggle(', source)
        self.assertNotIn('Toggle("Hands-Free', source)
        local = (APP / 'LocalOnlySetting.swift').read_text()
        self.assertIn('sensitive: true', local)
        self.assertIn('throw ControlRegistryFailure.unsupported', local)

    def test_voice_audit_reveals_the_complete_disclosure_without_exemptions(self):
        ui = (ROOT / 'Tests/SoftmaxUITests/SoftmaxUITests.swift').read_text()
        audit = ui.split('private func auditOnboardingAndSettings', 1)[1].split('private func resizeSettings', 1)[0]
        self.assertIn('reveal(disclosure, in: voiceScroll)', audit)
        self.assertIn('voiceScroll.frame.contains(disclosure.frame)', audit)
        self.assertIn('self.recordContrastFailure(issue)', audit)
        census = ui.split('let types: [XCUIElement.ElementType]', 1)[1].split('var actual:', 1)[0]
        self.assertIn('.menuButton', census)
        self.assertIn('.popUpButton', census)

    def test_permission_labels_use_pixel_aligned_body_text(self):
        source = (APP / 'PermissionsSettings.swift').read_text()
        # Titles flow through SettingsRow (pixel-aligned body text) from the guided plan.
        self.assertIn('SettingsRow(title: permission.title, subtitle: subtitle(permission))', source)
        self.assertNotIn('.modifier(SettingsRowText())', source)

    def test_inline_switches_omit_detached_labels_and_keep_accessible_press(self):
        controls = (ROOT / 'Surface/Sources/SoftmaxAppSurface/SwiftUIRegistration.swift').read_text()
        toggle = controls.split('public struct CogletToggle:', 1)[1]
        self.assertIn('showsLabel: Bool = true', toggle)
        self.assertIn('InlineSettingsSwitch(title: title, isOn: $isOn)', toggle)
        self.assertIn('Toggle(title, isOn: $isOn)', toggle)
        self.assertNotIn('.labelsHidden()', toggle)
        self.assertNotIn('.accessibilityAction(.default)', toggle)
        inline = controls.split('private struct InlineSettingsSwitch:', 1)[1].split('public struct CogletToggle:', 1)[0]
        self.assertIn('Control: NSSwitch', inline)
        self.assertIn('guard isEnabled else { return false }', inline)
        self.assertIn('performClick(nil)', inline)
        self.assertIn('view.setAccessibilityLabel(title)', inline)
        self.assertIn('view.isEnabled = enabled', inline)
        self.assertIn('binding.wrappedValue = sender.state == .on', inline)
        self.assertIn('.layoutPriority(1)', (APP / 'SettingsRowText.swift').read_text())
        windows = (APP / 'Windows.swift').read_text()
        self.assertIn('showsLabel: false, isOn: $model.orbEnabled', windows)
        mode_row = windows.split('SettingsRow(title: "Toggle mode",', 1)[1].split('Section {', 1)[0]
        self.assertIn('subtitle: "Press to start, press again to stop."', mode_row)
        self.assertIn('id: "settings.hotkey.toggle_mode"', mode_row)
        self.assertIn('showsLabel: false', mode_row)
        self.assertIn('isOn: $model.toggleMode', mode_row)
        login = windows.split('struct LoginItemControls:', 1)[1].split('struct OnboardingView:', 1)[0]
        self.assertIn('showsLabel: false', login)
        self.assertNotIn('.labelsHidden()', login)
        updates = (APP / 'Updates.swift').read_text().split('struct UpdatesView:', 1)[1]
        self.assertIn('showsLabel: false', updates)
        self.assertNotIn('.labelsHidden()', updates)


if __name__ == '__main__':
    unittest.main()

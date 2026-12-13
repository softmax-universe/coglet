"""Source guard only; native wire and SDK tests supply execution qualification."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
APP = ROOT / 'Sources/SoftmaxApp'


class SettingsSafetyPolicy(unittest.TestCase):
    def test_unqualified_os_commands_remain_refused_not_synthetic_success(self):
        cases = {
            'Windows.swift': ['settings.hotkey.input_monitoring',
                'settings.privacy.microphone_settings', 'settings.privacy.input_monitoring_settings',
                r'\(idPrefix).login_enable', r'\(idPrefix).login_disable', r'\(idPrefix).login_settings',
                'onboarding.permissions.request_input_monitoring', 'onboarding.permissions.input_monitoring_settings'],
            'OrbOverlay.swift': [r'\(idPrefix).microphone_settings'],
            'Menu.swift': ['menu.quit'],
            'HubSettings.swift': [r'\(idPrefix).pairing.import_qr'],
            'RuntimeSettings.swift': ['restartRuntime'],
        }
        for file, ids in cases.items():
            source = (APP / file).read_text()
            for identity in ids:
                with self.subTest(file=file, identity=identity):
                    tail = source.split('id: "' + identity + '"', 1)[1]
                    declaration = re.split(r'\)\s*\{|\baction:', tail, maxsplit=1)[0]
                    self.assertIn('sensitive: true', declaration)
                    self.assertIn('adapterSynchronous: false', declaration)

    def test_voice_provider_picker_and_every_alias_are_registered_sensitive(self):
        source = (APP / 'Windows.swift').read_text()
        ids = ['settings.audio.voice_route' + suffix for suffix in
               ['', '.local_mac', '.openai_realtime', '.gemini_live', '.text']]
        for identity in ids:
            with self.subTest(identity=identity):
                tail = source.split('id: "' + identity + '"', 1)[1]
                declaration = tail.split('failure: model.appControlFailure', 1)[0]
                self.assertIn('sensitive: true', declaration)
        self.assertIn('}.pickerStyle(.radioGroup).labelsHidden()', source)
        picker = (ROOT / 'Surface/Sources/SoftmaxAppSurface/SwiftUIRegisteredPicker.swift').read_text()
        self.assertEqual(picker.count('sensitive: Bool = false'), 2)
        self.assertEqual(picker.count('label: label, sensitive: sensitive, verbs:'), 2)
        self.assertNotIn('receives that audio after release', source)

    def test_sensitive_async_commands_refuse_before_external_effect(self):
        cases = [('SoftmaxApp.swift', 'func requestMicrophone(context:', 'AVCaptureDevice.requestAccess'),
                 ('Updates.swift', 'func checkForUpdates(context:', 'availability.command.run'),
                 ('HubSettings.swift', 'private func connect(context:', 'connection.enrollOnce'),
                 ('HubSettings.swift', 'userFailure: { failed = true }) { context in', 'connection.signOutOnce')]
        for file, method, effect in cases:
            command = (APP / file).read_text().split(method, 1)[1]
            self.assertLess(command.index('guard context == nil else { throw ControlRegistryFailure.unsupported }'), command.index(effect))

    def test_automation_trust_controls_are_observable_but_not_guest_invokable(self):
        source = (APP / 'Automation/MacOSAutomationSettings.swift').read_text()
        helper = source.split('@MainActor private extension View {', 1)[1].split('struct MacOSAutomationSettings', 1)[0]
        self.assertIn('sensitive: true', helper)
        self.assertIn('throw ControlRegistryFailure.unsupported', helper)
        self.assertIn('"redacted"', helper)
        self.assertNotIn('policy.', helper)
        self.assertEqual(source.count('.nativeAutomationSetting(id:'), 4)
        for suffix in ['supervised_drive', 'finder_window_counts', 'accessibility_settings', 'input_monitoring_settings']:
            self.assertEqual(source.count('id: "settings.connectedapps.macos.' + suffix + '"'), 1)
        self.assertNotIn('CogletToggle(', source)
        self.assertIn('MacOSAutomationSettings(registry: model.appControls, failure: model.appControlFailure,\n'
                      '                                openPrivacy: model.openPrivacy)',
                      (APP / 'Windows.swift').read_text())

    def test_input_monitoring_settings_register_before_opening_and_keep_test_guard(self):
        source = (APP / 'SoftmaxApp.swift').read_text()
        command = source.split('func openPrivacy(_ pane: String)', 1)[1].split('\n    }', 1)[0]
        self.assertLess(command.index('guard !testing'), command.index('NativePrivacySettings.open'))
        self.assertIn('requestAccess: { self.requestInputMonitoring() }', command)
        native = (APP / 'PrivacySettings.swift').read_text()
        self.assertIn('if pane == "Privacy_ListenEvent"', native)
        self.assertIn('status: .inputMonitoring(granted: CGPreflightListenEventAccess())', native)
        self.assertIn('requestAccess: requestAccess', native)
        self.assertIn('openSettings: { NSWorkspace.shared.open(url) }', native)
        request = source.split('func requestInputMonitoring()', 1)[1].split('\n    }', 1)[0]
        self.assertIn('CGRequestListenEventAccess()', request)
        automation = (APP / 'Automation/MacOSAutomationSettings.swift').read_text()
        self.assertIn('let openPrivacy: (String) -> Void', automation)
        self.assertNotIn('NSWorkspace.shared.open', automation)
        self.assertIn('Button("Input Monitoring Settings") { openPrivacy("Privacy_ListenEvent") }', automation)

    def test_automation_copy_uses_opaque_surface_ink(self):
        source = (APP / 'Automation/MacOSAutomationSettings.swift').read_text()
        self.assertIn('@Environment(\\.colorScheme) private var scheme', source)
        self.assertIn('.foregroundColor(scheme == .dark ? SoftmaxDesignTokens.Dark.ink : SoftmaxDesignTokens.Light.ink)', source)
        self.assertNotIn('.foregroundStyle(.primary)', source)

    def test_automation_audit_renders_complete_group_and_preserves_scrolling(self):
        source = (ROOT / 'Tests/SoftmaxUITests/SoftmaxUITests.swift').read_text()
        audit = source.split('private func auditOnboardingAndSettings(', 1)[1].split('private func resizeSettings(', 1)[0]
        self.assertLess(audit.index('resizeSettings(settings, height: originalHeight + 180, width: 1024)'),
                        audit.index('viewport.contains(settings.groups["Connected Apps settings"].frame)'))
        settings_audit = audit.split('for section in [', 1)[1]
        self.assertLess(settings_audit.index('viewport.contains(settings.groups["Connected Apps settings"].frame)'),
                        settings_audit.index('try app.performAccessibilityAudit'))
        self.assertIn('return self.isSystemChrome(issue)', audit)
        self.assertIn('resizeSettings(settings, height: originalHeight, width: originalWidth)', audit)
        resize = source.split('private func resizeSettings(', 1)[1].split('private func revealAutomationPolicy(', 1)[0]
        self.assertIn('screen.visibleFrame', resize)
        self.assertIn('titlebar.press(', resize)
        self.assertIn('min(height, visible.height)', resize)
        self.assertIn('min(width ?? settings.frame.width, visible.width)', resize)
        self.assertIn('abs(settings.frame.width - targetWidth)', resize)
        self.assertIn('CGVector(dx: 1, dy: 0.5)', resize)
        self.assertIn('CGVector(dx: 0.5, dy: 1)', resize)
        self.assertNotIn('CGVector(dx: 1, dy: 1)', resize)
        # Every other section retains the shipping-size native contrast audit.
        self.assertLess(audit.index('if section == "Connected Apps"'),
                        audit.index('resizeSettings(settings, height: originalHeight + 180'))
        self.assertIn('standard-automation-scrolled', audit)
        self.assertIn('largest-automation-scrolled', source)
        chrome = source.split('private func isSystemChrome(', 1)[1].split('func testOnboardingAndEverySettingsSectionAccessibilityAudit', 1)[0]
        self.assertNotIn('.contrast', chrome)

    def test_audit_uses_real_display_and_restores_it_without_weakening_checks(self):
        source = (ROOT / 'Tests/SoftmaxUITests/SoftmaxUITests.swift').read_text()
        test = source.split('func testOnboardingAndEverySettingsSectionAccessibilityAudit()', 1)[1].split('private func auditOnboardingAndSettings(', 1)[0]
        self.assertLess(test.index('try prepareAccessibilityAuditDisplay()'), test.index('try auditOnboardingAndSettings'))
        self.assertIn('defer { restoreDisplay() }', test)
        self.assertIn('CGDisplayCopyAllDisplayModes(display, nil)', test)
        self.assertIn('$0.pixelWidth == $0.width && $0.pixelHeight == $0.height', test)
        self.assertIn('CGDisplaySetDisplayMode(display, mode, nil)', test)
        self.assertIn('CGDisplaySetDisplayMode(display, original, nil)', test)
        self.assertNotIn('XCTSkip', test)
        audit = source.split('private func auditOnboardingAndSettings(', 1)[1].split('private func resizeSettings(', 1)[0]
        fresh = audit.split('resizeSettings(settings, height: originalHeight, width: originalWidth)', 1)[1]
        self.assertLess(fresh.index('app.terminate()'), fresh.index('app.launch()'))
        self.assertLess(fresh.index('app.launch()'), fresh.index('revealAutomationPolicy('))

    def test_scroll_reveal_requires_native_hittability_before_stopping(self):
        source = (ROOT / 'Tests/SoftmaxUITests/SoftmaxUITests.swift').read_text()
        reveal = source.split('private func reveal(_ element:', 1)[1].split('func testLargestTextScrolling()', 1)[0]
        loop = reveal.split('for _ in 0..<8 {', 1)[1].split('XCTAssertTrue(scroll.frame.contains', 1)[0]
        self.assertIn('if scroll.frame.contains(element.frame) && element.isHittable { break }', loop)
        self.assertIn('element.frame.midY < scroll.frame.midY', loop)
        self.assertIn('scroll.scroll(byDeltaX: 0, deltaY: aboveCenter ? 200 : -200)', loop)
        self.assertIn('if element.frame == old { break }', loop)
        self.assertIn('scroll.frame.contains(element.frame) && element.isHittable', reveal)
        self.assertIn('XCTAssertEqual(result, .completed', reveal)
        self.assertNotIn('.click()', reveal)

    def test_long_automation_warning_uses_predicate_not_identifier_subscript(self):
        source = (ROOT / 'Tests/SoftmaxUITests/SoftmaxUITests.swift').read_text()
        reveal = source.split('private func revealAutomationPolicy(', 1)[1].split('private func reveal(', 1)[0]
        self.assertIn('settings.staticTexts.matching(NSPredicate(format: "value == %@ OR label == %@",', reveal)
        self.assertIn('guard warning.waitForExistence(timeout: 5) else {', reveal)
        self.assertNotIn('settings.staticTexts[', reveal)
        self.assertIn('Existing name allowlists do not authorize execution.', reveal)

    def test_isolated_automation_tests_exclude_app_settings_ui(self):
        project = (ROOT / 'project.yml').read_text()
        target = project.split('  MacOSStepConsentTests:', 1)[1].split('  ScreenCaptureExclusionTests:', 1)[0]
        self.assertRegex(target, r'      - path: Sources/SoftmaxApp/Automation\n(?:        #[^\n]*\n)*        excludes:\n          - MacOSAutomationSettings.swift')
        self.assertIn('      - path: Tests/MacOSStepConsentTests', target)
        app = project.split('  SoftmaxApp:', 1)[1].split('  SoftmaxBrowserHost:', 1)[0]
        self.assertIn('      - path: Sources/SoftmaxApp\n', app)
        self.assertNotIn('MacOSAutomationSettings.swift', app)

    def test_setting_and_secret_closed_projection_preserved(self):
        source = (APP / 'SoftmaxApp.swift').read_text().split('private func appSnapshot()', 1)[1]
        self.assertNotIn('dictionaryRepresentation', source)
        self.assertNotIn('loadKey', source)
        self.assertNotIn('errorMessage', source)
        for key in ['appearance', 'text_size', 'floating_orb', 'talk_mode', 'sound_cues', 'launch_at_login', 'hotkey']:
            self.assertIn('("' + key + '"', source)
        hub = (APP / 'HubSettings.swift').read_text()
        self.assertIn('role: secure ? "secure_field" : "text_field", label: label, sensitive: true, secure: secure', hub)


if __name__ == '__main__':
    unittest.main()

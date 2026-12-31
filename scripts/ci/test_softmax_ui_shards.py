"""Fail closed on UI shard coverage, scheduling, artifacts and qualification."""
import copy
from pathlib import Path
import re
import subprocess
import os
import unittest

import ci_tree_hash as th
from test_ci_tree_hash_mac import _shard_jobs

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = ROOT / '.github/workflows/softmax-mac-deep.yml'
MOVED = {
    'HubPairingValidationTests', 'SoftmaxCatalogCoverageExtensionTests',
    'CommandPaletteLayoutTests', 'AppSurfaceWireTests', 'AppSurfaceCommonConformanceTests',
}


def jobs():
    return dict(re.findall(r'^  ([\w-]+):\n(.*?)(?=^  [\w-]+:\n|\Z)',
                           WORKFLOW.read_text(), re.M | re.S))


class UIShardTests(unittest.TestCase):
    def test_partition_covers_new_classes_by_default_without_overlap(self):
        layout = jobs()
        first, second = layout['macos-snapshots'], layout['macos-ui-tests-2']
        skips = re.findall(r'-skip-testing:SoftmaxUITests/(\w+)', first)
        only = re.findall(r'-only-testing:SoftmaxUITests/(\w+)', second)
        self.assertEqual(set(skips), MOVED)
        self.assertEqual(set(only), MOVED)
        self.assertEqual(len(skips), len(MOVED))
        self.assertEqual(len(only), len(MOVED))
        self.assertEqual(re.findall(r'-only-testing:(\S+)', first), ['SoftmaxUITests'])
        self.assertNotIn('-skip-testing:', second)
        # Pin actual class names, not just two equal but misspelled lists.
        classes = set()
        for path in (ROOT / 'apps/softmax-mac/Tests/SoftmaxUITests').glob('*.swift'):
            classes.update(re.findall(r'class (\w+): XCTestCase', path.read_text()))
        self.assertTrue(MOVED <= classes)
        # A hypothetical new class belongs to shard 1 without editing a list.
        for name in classes | {'FutureUITests'}:
            self.assertEqual(int(name not in skips) + int(name in only), 1)
        self.assertNotIn('HubDevelopmentUITests', skips)
        self.assertNotIn('HubDevelopmentUITests', only)

    def test_same_selection_and_build_environment_independent_runners(self):
        first, second = (jobs()[name] for name in ('macos-snapshots', 'macos-ui-tests-2'))
        self.assertEqual(first.split('    steps:')[0], second.split('    steps:')[0])
        for name in ('Build mock peer and real speech fixture for GUI qualification',
                     'Install XcodeGen', 'Generate project',
                     'Prebuild all 5 Rust helpers once with shared target dir (dev debug, host-only)'):
            pattern = r'      - name: ' + re.escape(name) + r'\n.*?(?=      - |\Z)'
            self.assertEqual(re.search(pattern, first, re.S)[0], re.search(pattern, second, re.S)[0])
        for job in (first, second):
            self.assertIn('uses: ./.github/actions/softmax-ui-setup', job)
            self.assertNotIn('download-artifact', job)
        for name in ('Ordinary AppKit', 'Render native design matrix', 'Compare reviewed native snapshots'):
            self.assertIn(name, first)
            self.assertNotIn(name, second)
        artifacts = [re.findall(r'          name: (.+)', job) for job in (first, second)]
        self.assertTrue(set(artifacts[0]).isdisjoint(artifacts[1]))
        self.assertEqual(set(artifacts[1]), {'Softmax-ui-2-live-window-audit-evidence', 'Softmax-ui-2-test-results'})

    def test_second_job_result_is_binding_in_every_gate_branch(self):
        gate = jobs()['softmax-mac-deep-gate']
        self.assertIn('UI_TESTS_2_RESULT: ${{ needs.macos-ui-tests-2.result }}', gate)
        script = gate.split('        run: |\n', 1)[1].split('      - uses:', 1)[0]
        script = '\n'.join(line[10:] for line in script.splitlines())
        for selected, ui, reuse, event, draft, build, snap in [
            ('true', 'true', 'false', 'schedule', 'false', 'success', 'success'),
            ('true', 'false', 'false', 'schedule', 'false', 'success', 'skipped'),
            ('false', 'false', 'false', 'schedule', 'false', 'skipped', 'skipped'),
            ('true', 'true', 'true', 'pull_request', 'false', 'skipped', 'skipped'),
            ('true', 'true', 'false', 'pull_request', 'true', 'skipped', 'skipped'),
        ]:
            for result in ('success', 'skipped', 'failure', 'cancelled', ''):
                with self.subTest(selected=selected, ui=ui, reuse=reuse, draft=draft, result=result):
                    env = dict(os.environ, EVENT_NAME=event, IS_DRAFT=draft, PATHS_RESULT='success',
                               BUILD_SELECTED=selected, UI_APP_SELECTED=ui, REUSE_VERIFIED=reuse,
                               SWIFT_RESULT=build, RUNTIME_RESULT=build, APP_RESULT=build,
                               SNAPSHOTS_RESULT=snap, UI_TESTS_2_RESULT=result)
                    proc = subprocess.run(['bash', '-e', '-o', 'pipefail', '-c', script], env=env)
                    self.assertEqual(proc.returncode == 0, result == snap)

    def test_reuse_requires_unique_successful_second_job_and_ui_step(self):
        good = _shard_jobs(ui_app=True) + [{
            'name': 'macos-snapshots', 'status': 'completed', 'conclusion': 'success',
            'steps': [{'name': s, 'conclusion': 'success'} for s in th.REQUIRED_SNAPSHOT_STEPS],
        }]

        def verify(items, ui=True):
            by_name = {}
            for job in items:
                by_name.setdefault(job['name'], []).append(job)
            return th._verify_mac_jobs(by_name, run_id=1, require_xcframework=False,
                                       require_attestation_step=True, require_ui_app=ui)[0]

        self.assertTrue(verify(good))
        second = next(job for job in good if job['name'] == 'macos-ui-tests-2')
        missing = [job for job in good if job is not second]
        self.assertFalse(verify(missing))
        self.assertTrue(verify(missing, ui=False))
        self.assertFalse(verify(good + [second]))
        for conclusion in ('failure', 'skipped', 'cancelled', ''):
            for target in ('job', 'step'):
                bad = copy.deepcopy(second)
                (bad if target == 'job' else bad['steps'][0])['conclusion'] = conclusion
                self.assertFalse(verify(missing + [bad]))
        bad = dict(second, steps=[])
        self.assertFalse(verify(missing + [bad]))
        self.assertIn('name: Build and test app (UI shard 2)', jobs()['macos-ui-tests-2'])


if __name__ == '__main__':
    unittest.main()

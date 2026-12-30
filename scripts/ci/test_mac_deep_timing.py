import copy
import unittest
from pathlib import Path

from mac_deep_timing import summarize


class TimingTests(unittest.TestCase):
    def setUp(self):
        self.run = {'status': 'completed', 'html_url': 'https://example.test/run',
                        'head_sha': 'abc', 'run_attempt': 1, 'conclusion': 'failure',
                        'created_at': '2026-12-30T00:00:00Z', 'updated_at': '2026-12-30T00:03:00Z'}
        self.jobs = {'total_count': 2, 'jobs': [
            {'id': 1, 'run_attempt': 1, 'name': 'macos-snapshots', 'status': 'completed', 'conclusion': 'failure',
                 'started_at': '2026-12-30T00:01:00Z', 'completed_at': '2026-12-30T00:03:00Z',
                 'steps': [{'name': 'UI', 'conclusion': 'failure',
                             'started_at': '2026-12-30T00:02:00Z', 'completed_at': '2026-12-30T00:03:00Z'}]},
            {'id': 2, 'run_attempt': 1, 'name': 'changes', 'status': 'completed', 'conclusion': 'success',
                 'started_at': '2026-12-30T00:00:00Z', 'completed_at': '2026-12-30T00:00:30Z'}]}

    def test_wall_includes_queue_but_mac_minutes_do_not(self):
        result = summarize(self.run, self.jobs)
        self.assertEqual(result['wall_seconds'], 180)
        self.assertEqual(result['mac_runner_minutes'], 2)
        self.assertEqual(result['longest_mac_job_seconds'], 120)
        self.assertEqual(result['jobs'][0]['steps'][0]['seconds'], 60)
        self.assertEqual(result['conclusion'], 'failure')

    def test_parallel_mac_jobs_sum_occupancy_not_wall(self):
        job = copy.deepcopy(self.jobs['jobs'][0])
        job.update(id=3, name='macos-ui-tests-2')
        self.jobs['jobs'].append(job)
        self.jobs['total_count'] = 3
        self.assertEqual(summarize(self.run, self.jobs)['mac_runner_minutes'], 4)

    def test_rerun_counts_every_execution_once(self):
        first = self.jobs['jobs'][0]
        passed = dict(first, id=3, name='macos-app-release', runner_id=7)
        rerun = dict(first, id=4, run_attempt=2, conclusion='success',
                     started_at='2026-12-30T00:04:00Z', completed_at='2026-12-30T00:07:00Z')
        carried = dict(passed, id=5, run_attempt=2)
        self.jobs['jobs'] += [rerun, carried, passed]
        self.jobs['total_count'] = 5
        self.run.update(run_attempt=2, conclusion='success', updated_at='2026-12-30T00:07:00Z')
        result = summarize(self.run, self.jobs)
        self.assertEqual(result['mac_runner_minutes'], 7)
        self.assertEqual(result['wall_seconds'], 420)
        self.assertEqual(result['attempts_included'], [1, 2])
        self.assertEqual({row['id']: (row['attempt'], row['reused_from_attempt'])
                          for row in result['jobs']},
                         {1: (1, None), 2: (1, None), 3: (1, None), 4: (2, None), 5: (2, 1)})

    def test_latest_attempt_only_refused(self):
        self.run['run_attempt'] = 2
        for job in self.jobs['jobs']:
            job['run_attempt'] = 2
        with self.assertRaisesRegex(ValueError, 'filter=all'):
            summarize(self.run, self.jobs)

    def test_skipped_job_with_reversed_times_is_zero(self):
        self.jobs['jobs'][0].update(conclusion='skipped', completed_at='2026-12-30T00:00:50Z')
        self.assertEqual(summarize(self.run, self.jobs)['mac_runner_minutes'], 0)

    def test_incomplete_duplicate_and_running_jobs_refused(self):
        for change in ('page', 'duplicate', 'running', 'negative'):
            with self.subTest(change=change):
                jobs = copy.deepcopy(self.jobs)
                if change == 'page': jobs['total_count'] += 1
                if change == 'duplicate': jobs['jobs'][1]['id'] = 1
                if change == 'running': jobs['jobs'][0]['status'] = 'in_progress'
                if change == 'negative': jobs['jobs'][0]['completed_at'] = '2026-12-29T00:00:00Z'
                with self.assertRaises(ValueError): summarize(self.run, jobs)
        self.run['status'] = 'in_progress'
        with self.assertRaises(ValueError): summarize(self.run, self.jobs)

    def test_build_cache_save_precedes_tests_not_producers(self):
        workflow = (Path(__file__).resolve().parents[2] / '.github/workflows/softmax-mac-deep.yml').read_text()
        for job, producer, test in (
            ('macos-runtime-conformance', 'Install real compiled speech and trap guests',
             'RuntimeHostTests + HelperCrashRecoveryTests'),
            ('macos-snapshots', 'Prebuild all 5 Rust helpers once', 'Build and test app (UI smoke)')):
            section = workflow.split('  ' + job + ':\n', 1)[1].split('\n  macos-', 1)[0]
            save = section.index('      - name: Save prebuilt Rust binaries\n')
            self.assertLess(section.index('      - name: ' + producer), save)
            self.assertLess(save, section.index('      - name: ' + test))
            step = section[save:].split('      - name:', 2)[1]
            self.assertNotIn('always()', step)
            self.assertNotIn('!cancelled()', step)
            self.assertIn("github.event_name != 'pull_request'", step)


if __name__ == '__main__':
    unittest.main()

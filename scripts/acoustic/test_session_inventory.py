"""Inventory regressions using retained real samples, never new acoustic evidence."""
import json
from pathlib import Path
import shutil
import tempfile
import unittest
import analyze


class SessionInventoryTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(__file__).resolve().parents[2]
        self.source = self.root / 'docs/acoustic/m2b-followup-2026-11-29/measurement'
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.run_dir = Path(self.temp.name) / 'session'
        shutil.copytree(self.source, self.run_dir)

    def failures(self):
        return analyze.session_inventory_failures(self.run_dir)

    def rows(self):
        return [json.loads(s) for s in (self.run_dir / 'runs.jsonl').read_text().splitlines()]

    def save(self, rows):
        (self.run_dir / 'runs.jsonl').write_text(''.join(json.dumps(r) + '\n' for r in rows))

    def test_retained_complete_inventory(self):
        self.assertEqual(self.failures(), [])

    def test_late_abort_above_threshold_minima_rejected(self):
        self.save(self.rows()[:-10])
        self.assertTrue(self.failures())

    def test_missing_error_or_calibration_completion_rejected(self):
        for text in (None, 'error: coreAudio(1852797029)\n', 'calibration only: snr_min_db=30\n'):
            if text is None:
                (self.run_dir / 'log.txt').unlink()
            else:
                (self.run_dir / 'log.txt').write_text(text)
            self.assertTrue(self.failures(), text)

    def test_duplicate_replacing_missing_trial_rejected(self):
        rows = self.rows()
        rows[-1] = rows[-2]
        self.save(rows)
        self.assertTrue(self.failures())

    def test_wrong_direct_frequency_rejected(self):
        rows = self.rows()
        rows[0]['frequency_hz'] = 1234
        self.save(rows)
        self.assertTrue(self.failures())

    def test_missing_or_malformed_requested_inventory_rejected(self):
        env = self.run_dir / 'env.txt'
        for text in ('', 'argv: --barge-runs nope\n', 'argv: --barge-runs 15 --capture-runs 20\n'):
            env.write_text(text)
            self.assertTrue(self.failures(), text)

    def test_cli_rejects_truncated_session_even_with_complete_marker(self):
        self.save(self.rows()[:-10])
        thresholds = self.source.parent / 'thresholds.json'
        self.assertEqual(analyze.main(['analyze.py', 'check', str(thresholds), str(self.run_dir)]), 1)

    def test_derive_rejects_incomplete_session(self):
        self.save(self.rows()[:-10])
        self.assertEqual(analyze.main(['analyze.py', 'derive', str(self.run_dir)]), 1)


if __name__ == '__main__':
    unittest.main()

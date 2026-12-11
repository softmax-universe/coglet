import importlib.util
from pathlib import Path
import unittest
import json
import subprocess
import sys

PATH = Path(__file__).resolve().parents[2] / 'tools/paired_runtime_clock.py'
spec = importlib.util.spec_from_file_location('paired_clock', PATH)
assert spec is not None and spec.loader is not None
clock = importlib.util.module_from_spec(spec)
spec.loader.exec_module(clock)


def sample(identity, logical, before, after):
    return dict(runtime_id=identity, instance='live-instance', logical_us=logical,
                before_us=before, after_us=after)


class PairedRuntimeClockTests(unittest.TestCase):
    def pair(self, origin=None, receiver=None, **kwargs):
        return clock.calibrate(
            origin or sample('origin', 1000, 100, 110),
            receiver or sample('receiver', 9000, 200, 220),
            max_uncertainty_us=kwargs.get('budget', 15),
            max_span_us=kwargs.get('span', 120))

    def test_duplicate_nested_members_refused(self):
        with self.assertRaisesRegex(ValueError, 'duplicate'):
            json.loads('{"origin":{"logical_us":1,"logical_us":2}}', object_pairs_hook=clock.unique_object)

    def test_sequential_samples_are_projected_to_same_instant(self):
        result = self.pair()
        self.assertEqual(result['receiver_clock_offset'], 7895)
        self.assertEqual(result['offset_lower_us'], 7880)
        self.assertEqual(result['offset_upper_us'], 7910)
        self.assertEqual(result['uncertainty_us'], 15)
        # Every possible observation instant lies within the interval.
        for origin_instant in range(100, 111):
            for receiver_instant in range(200, 221):
                actual = 8000 + origin_instant - receiver_instant
                self.assertLessEqual(result['offset_lower_us'], actual)
                self.assertGreaterEqual(result['offset_upper_us'], actual)

    def test_negative_and_zero_offsets(self):
        for offset in (-900000, 0, 8000000000):
            result = self.pair(sample('o', 1000000, 10, 10),
                               sample('r', 1000000 + offset, 10, 10), budget=0)
            self.assertEqual(result['receiver_clock_offset'], offset)

    def test_uncertainty_and_age_rejected(self):
        with self.assertRaises(ValueError):
            self.pair(budget=14)
        with self.assertRaises(ValueError):
            self.pair(span=119)

    def test_invalid_and_ambiguous_samples_rejected(self):
        bad_samples = [sample('origin', 1000, 10, 9),
                       sample('origin', True, 10, 11),
                       sample('origin', -1, 10, 11),
                       sample('', 1000, 10, 11),
                       {**sample('origin', 1000, 10, 11), 'wall_time': 123}]
        for value in bad_samples:
            with self.subTest(value=value), self.assertRaises(ValueError):
                self.pair(origin=value)
        with self.assertRaises(ValueError):
            self.pair(receiver=sample('origin', 9000, 200, 220))

    def test_cli_executes_and_refuses_ambiguous_input(self):
        command = [sys.executable, str(PATH), '--max-uncertainty-us', '15',
                   '--max-span-us', '120']
        pair = dict(origin=sample('o', 1000, 100, 110),
                    receiver=sample('r', 9000, 200, 220))
        result = subprocess.run(command, input=json.dumps(pair), text=True,
                                capture_output=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)['receiver_clock_offset'], 7895)
        for data in ('{}', 'x' * 8193, json.dumps({**pair, 'extra': True})):
            result = subprocess.run(command, input=data, text=True, capture_output=True)
            self.assertEqual(result.returncode, 2)
            self.assertEqual(result.stdout, '')

    def test_signed_offset_overflow_rejected(self):
        with self.assertRaises(ValueError):
            self.pair(receiver=sample('r', clock.U64_MAX, 200, 220))


if __name__ == '__main__':
    unittest.main()
"""Parser/literal controls only; live evidence is required by the lane runner."""
import importlib.util
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))
spec = importlib.util.spec_from_file_location('device_oracle', HERE / 'router2_publication_device_oracle.py')
assert spec is not None and spec.loader is not None
oracle = importlib.util.module_from_spec(spec)
spec.loader.exec_module(oracle)


class DeviceOracleControls(unittest.TestCase):
    def test_literal_payload_sign_and_nan_arithmetic(self):
        self.assertEqual(oracle.message(0xfff8000000000042),
                         'fff8000000000042fff80000000000427ff8000000000000'
                         '00000000ffc1234500000000ffc12345000000007fc00000')
        self.assertEqual(oracle.message(0x3ff0000000000000),
                         '3ff0000000000000bff00000000000004000000000000000'
                         '00000000ffc1234500000000ffc12345000000007fc00000')

    def test_strict_original_frame_chain(self):
        def frame(previous, number):
            value = dict(previous=previous, state=dict(n=number), journal=None)
            value['hash'] = oracle.sha(oracle.model.wire.encode(value))
            encoded = oracle.model.wire.encode(value)
            return len(encoded).to_bytes(4, 'big') + encoded, value
        first, one = frame(None, 1)
        second, two = frame(one['hash'], 2)
        self.assertEqual(oracle.read_frames(first + second), [one, two])
        for damaged in (b'', first[:-1], first + b'\x00', second + first,
                        first + second[:-1] + bytes([second[-1] ^ 1])):
            with self.assertRaises((ValueError, KeyError, TypeError)):
                oracle.read_frames(damaged)

    def test_runner_requires_both_original_device_observers(self):
        source = (HERE / 'run_router2_publication.py').read_text()
        self.assertIn('from router2_publication_device_oracle import verify as verify_device', source)
        self.assertIn('verify_device(out / "publication" / backend)', source)
        self.assertIn('independent-device-oracles.json', source)


if __name__ == '__main__':
    unittest.main()

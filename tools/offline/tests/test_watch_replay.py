"""Public byte API and subprocess CLI acceptance for offline watch replay."""

import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from tools.offline.common import InputError, canonical
from tools.offline.watch_replay import replay, Budget, Exhausted, Limits, evaluate, EvalError

ROOT = Path(__file__).resolve().parents[3]
READ = {"op": "Read", "pointer": "/hungry"}


def config(expr=READ, *, every=1, epsilon=0, names=("hungry",)):
    return json.dumps({"watches": [
        {"name": name, "expr": expr, "every": every, "epsilon": epsilon}
        for name in names]}).encode()


def records(values, ticks=None):
    ticks = range(len(values)) if ticks is None else ticks
    return b"".join(json.dumps({"tick": tick, "observation": {"hungry": value}}).encode() + b"\n"
                    for tick, value in zip(ticks, values))


class WatchReplayTests(unittest.TestCase):
    def cli(self, cfg, observations, *args):
        with tempfile.TemporaryDirectory() as directory:
            config_path = Path(directory) / "watches.json"
            input_path = Path(directory) / "observations.jsonl"
            config_path.write_bytes(cfg)
            input_path.write_bytes(observations)
            result = subprocess.run(
                [sys.executable, "-B", "-m", "tools.offline.watch_replay", str(input_path),
                 "--config", str(config_path), *args], cwd=ROOT,
                capture_output=True, timeout=10)
            self.assertEqual(config_path.read_bytes(), cfg)
            self.assertEqual(input_path.read_bytes(), observations)
            return result

    def test_watch_transition_emits_exactly_one_reason(self):
        cfg = config()
        data = records([False, True, True, True])
        expected = [{"tick": 1, "reason": "watch:hungry", "score": 510}]
        self.assertEqual(replay(cfg, data)["wakes"], expected)
        result = self.cli(cfg, data)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["wakes"], expected)
        self.assertEqual(replay(cfg, records([True, False, True]))["wakes"],
                         [{"tick": 0, "reason": "watch:hungry", "score": 510},
                          {"tick": 2, "reason": "watch:hungry", "score": 510}])
        self.assertEqual(replay(config(epsilon=510), records([True]))["wakes"], [])
        self.assertEqual(replay(config(epsilon=510), records([511]))["wakes"][0]["score"], 511)

    def test_sampling_uses_ticks_and_changed_uses_previous_observation(self):
        changed = {"op": "Changed", "expr": READ}
        cfg = config(changed, every=3)
        # Tick 3 equals tick 2 (not tick 0). Tick 6 differs from tick 5,
        # then a sampled false at 9 rearms; gaps do not imply synthetic samples.
        data = records([False, True, True, False, True, True, False], [0, 2, 3, 5, 6, 9, 12])
        self.assertEqual(replay(cfg, data)["wakes"],
                         [{"tick": 6, "reason": "watch:hungry", "score": 510},
                          {"tick": 12, "reason": "watch:hungry", "score": 510}])
        self.assertEqual(replay(cfg, records([True], [3]))["wakes"], [])
        # A sampled high persists across an unsampled false.
        self.assertEqual(len(replay(config(every=3), records([True, False, True], [0, 1, 3]))["wakes"]), 1)
        # Previous JSON null is not confused with an absent previous snapshot.
        data = b'{"tick":0,"observation":null}\n{"tick":1,"observation":false}\n'
        self.assertEqual(replay(config({"op": "Changed", "expr": {"op": "Read", "pointer": ""}}), data)
                         ["wakes"][0]["tick"], 1)

    def test_shared_budget_exhaustion_produces_no_partial_report(self):
        cfg = config(names=("first", "second"))
        data = records([False, True])
        # Measure the shared work used by one evaluator call, then allow only
        # enough for validation + one watch, not two independently reset meters.
        meter = Budget(1_000_000)
        evaluate({"op": "Literal", "value": None}, {"hungry": False}, budget=meter)
        validation = meter.used
        evaluate(READ, {"hungry": False}, budget=meter)
        allowance = meter.used + 2
        self.assertGreater(allowance, validation)
        with self.assertRaises(Exhausted):
            replay(cfg, data, operations=allowance)
        result = self.cli(cfg, data, "--operations", str(allowance))
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertIn(b"operations", result.stderr)
        # Output allowance is aggregate across simultaneous proposals too.
        one = replay(config(names=("first",)), records([True]))["wakes"]
        cap = len(canonical(one).encode())
        self.assertEqual(len(replay(config(names=("first",)), records([True]), output_bytes=cap)["wakes"]), 1)
        with self.assertRaises(Exhausted):
            replay(cfg, records([True]), output_bytes=cap)
        # A later failure discards earlier successful proposals on stdout.
        result = self.cli(config(), records([True]) + b'{"tick":1,"observation":{}}\n')
        self.assertEqual((result.returncode, result.stdout), (2, b""))

    def test_missing_kernel_and_regressed_ticks_refuse(self):
        cfg = config({"op": "Call", "name": "unavailable", "args": []})
        result = self.cli(cfg, records([True]))
        self.assertEqual((result.returncode, result.stdout), (2, b""))
        self.assertIn(b"missing kernel: unavailable", result.stderr)
        for ticks in ([4, 3], [4, 4], [True, 4], [-1, 4], [0, 1 << 64]):
            with self.subTest(ticks=ticks), self.assertRaises(InputError):
                replay(config(), records([True, False], ticks))
        result = self.cli(config(), records([True, False], [2, 1]))
        self.assertEqual((result.returncode, result.stdout), (2, b""))
        self.assertIn(b"strictly increasing", result.stderr)
        # No configurable module names or executable callbacks are accepted.
        cfg = json.loads(config())
        cfg["kernels"] = {"evil": "os.system"}
        with self.assertRaises(InputError):
            replay(json.dumps(cfg).encode(), records([True]))

    def test_replay_digest_and_input_bytes_are_stable(self):
        cfg, data = config(), records([False, True, True])
        before = (cfg, data)
        first = replay(cfg, data)
        second = replay(cfg, data)
        self.assertEqual(first, second)
        self.assertEqual(before, (cfg, data))
        self.assertEqual(first["config_sha256"], hashlib.sha256(cfg).hexdigest())
        self.assertEqual(first["observations_sha256"], hashlib.sha256(data).hexdigest())
        content = copy.deepcopy(first)
        digest = content.pop("digest")
        self.assertEqual(digest, hashlib.sha256(canonical(content).encode()).hexdigest())
        self.assertNotEqual(digest, replay(cfg + b"\n", data)["digest"])
        a, b = self.cli(cfg, data), self.cli(cfg, data)
        self.assertEqual(a.returncode, 0, a.stderr)
        self.assertEqual(a.stdout, b.stdout)
        self.assertEqual(a.stdout, canonical(first).encode() + b"\n")
        self.assertNotEqual(digest, replay(cfg, data, operations=999_999)["digest"])

    def test_strict_admission_and_bounds(self):
        for data in (b"", b"\n", b'{"tick":0,"tick":1,"observation":{}}\n',
                     b'{"tick":0,"observation":{"unused":1.0}}\n',
                     b'{"tick":0,"observation":{"unused":NaN}}\n'):
            with self.subTest(data=data), self.assertRaises(InputError):
                replay(config(), data)
        cfg = json.loads(config())
        for field, value in (("every", 0), ("every", True), ("epsilon", 1001), ("epsilon", False)):
            invalid = copy.deepcopy(cfg)
            invalid["watches"][0][field] = value
            with self.subTest(field=field, value=value), self.assertRaises(InputError):
                replay(json.dumps(invalid).encode(), records([True]))
        for expr in ({"op": "Unknown"}, {"op": "Read", "pointer": "/hungry", "extra": 0}):
            with self.assertRaises(EvalError):
                replay(config(expr, every=10), records([True], [1]))
        with self.assertRaises(EvalError):
            replay(config(), records([1001]))
        deep = None
        for _ in range(66):
            deep = [deep]
        with self.assertRaises(EvalError):
            replay(config(every=10), b'{"tick":1,"observation":' + json.dumps(deep).encode() + b'}\n')

    def test_shared_sdk_budget_preserves_per_call_limit_and_defaults(self):
        expr, obs = {"op": "Literal", "value": True}, {}
        self.assertTrue(evaluate(expr, obs))
        shared = Budget(1_000_000)
        with self.assertRaises(Exhausted):
            evaluate(expr, obs, limits=Limits(max_operations=1), budget=shared)
        meter = Budget(1_000_000)
        evaluate(expr, obs, budget=meter)
        used = meter.used
        shared = Budget(used)
        self.assertTrue(evaluate(expr, obs, budget=shared))
        with self.assertRaises(Exhausted):
            evaluate(expr, obs, budget=shared)
        self.assertEqual(shared.used, used)
        self.assertTrue(evaluate(expr, obs))


if __name__ == "__main__":
    unittest.main()

"""Executable exported-metadata trials; no provider or production data."""
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("influence_replay", HERE / "main.py")
assert spec is not None and spec.loader is not None
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)


def candidate(key="a", revision=1):
    return {"id": key, "revision": revision}


def header(items=None):
    return {"version": 1, "candidates": items if items is not None else [candidate()]}


def served(episode=1, items=None):
    return {"type": "served", "episode": episode,
            "candidates": items if items is not None else [candidate()]}


def feedback(episode=1, key="a", revision=1, score=1000):
    return {"type": "feedback", "episode": episode, "id": key,
            "revision": revision, "score_permille": score}


def wire(rows):
    return b"".join(m.encode(row) + b"\n" for row in rows)


class ReplayTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.source = self.root / "export.jsonl"

    def load(self, rows):
        self.source.write_bytes(wire(rows))
        return m.load(self.source)

    def run_cli(self, raw, *args):
        self.source.write_bytes(raw)
        result = subprocess.run([sys.executable, str(HERE / "main.py"),
                                 str(self.source), *map(str, args)], capture_output=True,
                                timeout=10)
        self.assertEqual(self.source.read_bytes(), raw)
        return result

    def refuses(self, rows, code):
        with self.assertRaises(m.Refusal) as caught:
            m.replay(self.load(rows))
        self.assertEqual(caught.exception.code, code)

    def test_cli_50_episode_trial_and_deterministic_replay(self):
        items = [candidate("harmful"), candidate("beneficial")]
        rows = [header(items)]
        for number in range(1, 51):
            rows += [served(number, items), feedback(number, "beneficial", score=1000),
                     feedback(number, "harmful", score=-1000)]
        raw = wire(rows)
        first = self.run_cli(raw)
        second = self.run_cli(raw)
        self.assertEqual(first.returncode, 0, first.stderr)
        self.assertEqual(first.stdout, second.stdout)
        self.assertEqual(first.stderr, b"")
        result = json.loads(first.stdout)
        self.assertEqual(result["ranking"], [dict(candidate("beneficial"), weight_ppm=925925),
                                             dict(candidate("harmful"), weight_ppm=-925925)])
        self.assertEqual(result["evidence"], {"served_episodes": 50, "applied_feedback": 100})
        self.assertEqual(result["snapshot"]["records"]["harmful"]["sum_permille"], -50000)
        output = self.root / "result.json"
        published = self.run_cli(raw, "--output", output)
        self.assertEqual(published.returncode, 0, published.stderr)
        self.assertEqual(published.stdout, b"")
        self.assertEqual(output.read_bytes(), first.stdout)
        print("50-episode recorded-score trial: beneficial=925925 harmful=-925925; replay byte-identical")

    def test_hand_checked_vectors_and_utf8_ties(self):
        for count, total, expected in [(0, 0, 0), (1, 1000, 200000),
                                       (2, -1, -166), (3, 1, 142), (50, -50000, -925925)]:
            self.assertEqual(m.weight({"count": count, "sum_permille": total}), expected)
        items = [candidate("é"), candidate("z"), candidate("e\u0301"), candidate("A")]
        result = json.loads(m.replay(self.load([header(items)])))
        self.assertEqual([r["id"] for r in result["ranking"]], ["A", "e\u0301", "z", "é"])

    def test_replay_conflict_and_binding_refusals(self):
        base = [header(), served(), feedback()]
        self.refuses(base + [feedback()], "replay")
        self.refuses(base + [feedback(score=-1)], "conflict")
        self.refuses([header(), feedback()], "unknown_episode")
        self.refuses([header(), served(), feedback(key="b")], "not_served")
        self.refuses([header(), served(), feedback(revision=2)], "revision_mismatch")
        self.refuses([header(), served(), served()], "episode_order")
        self.refuses([header(), served(2), served(1)], "episode_order")

    def test_revision_reset_stale_feedback_and_candidates(self):
        rows = [header([candidate(revision=2)]), served(), feedback(),
                served(2, [candidate(revision=2)])]
        result = json.loads(m.replay(self.load(rows)))
        self.assertEqual(result["ranking"][0]["weight_ppm"], 0)
        self.refuses(rows + [feedback()], "replay")
        self.refuses([header(), served(), served(2, [candidate(revision=2)]), feedback()],
                     "stale_revision")
        self.refuses(rows + [served(3)], "stale_revision")
        self.refuses([header(), served(1, [candidate(revision=2)])], "stale_revision")
        newer = json.loads(m.replay(self.load([header([candidate(revision=3)]), served(), feedback()])))
        self.assertEqual(newer["ranking"][0]["weight_ppm"], 0)

    def test_eviction_preserves_weight_and_anti_replay(self):
        rows = [header(), served(), feedback()]
        rows += [served(i) for i in range(2, 258)]
        result = json.loads(m.replay(self.load(rows)))
        self.assertEqual(result["ranking"][0]["weight_ppm"], 200000)
        self.assertEqual(len(result["snapshot"]["episodes"]), 256)
        self.assertEqual(result["snapshot"]["evicted_through"], 1)
        self.refuses(rows + [feedback()], "evicted")
        self.refuses(rows + [served()], "episode_order")
        self.refuses(rows + [feedback(episode=258)], "unknown_episode")

    def test_strict_json_and_final_lines_cli_nonzero(self):
        valid = wire([header()])
        invalid = [valid[:-1], valid + b"{\n", valid + b"\n", b"\xff\n",
                   b'{"version":1,"version":1,"candidates":[]}\n',
                   b'{"version":NaN,"candidates":[]}\n',
                   b'{"version":1,"candidates":[{"id":"a","id":"b","revision":1}]}\n',
                   b"[" * 2000 + b"\n"]
        for raw in invalid:
            with self.subTest(raw=raw[:40]):
                result = self.run_cli(raw)
                self.assertEqual(result.returncode, 2)
                self.assertEqual(result.stdout, b"")
                self.assertIsInstance(json.loads(result.stderr)["refusal"], str)

    def test_schema_types_and_scalar_bounds(self):
        bad_rows = [header(), header(), header(), served(), served(), feedback(), feedback()]
        changes = [("version", True), ("version", 2), ("extra", "SECRET"),
                   ("episode", True), ("episode", 0), ("revision", True),
                   ("score_permille", 1001)]
        for row, (key, value) in zip(bad_rows, changes):
            row[key] = value
            with self.subTest(key=key, value=value), self.assertRaises(m.Refusal):
                self.load([row] if "version" in row else [header(), row])
        for value in [0, -1, True, 1.0, "1", m.U64_MAX + 1, None]:
            with self.subTest(value=value), self.assertRaises(m.Refusal):
                self.load([header([candidate(revision=value)])])
        for key in ["", "a" * 129, "é" * 65, "a\n", "\x7f", "\ud800", 4, None]:
            with self.subTest(key=repr(key)), self.assertRaises((m.Refusal, UnicodeError)):
                self.load([header([candidate(key)])])
        for score in [-1001, True, 0.0, None]:
            with self.subTest(score=score), self.assertRaises(m.Refusal):
                self.load([header(), served(), feedback(score=score)])
        for row in [{}, [], {"type": "unknown"}, {"type": "feedback"}]:
            with self.subTest(row=row), self.assertRaises(m.Refusal):
                self.load([header(), row])

    def test_candidate_and_id_boundaries(self):
        items = [candidate(str(i)) for i in range(8)]
        self.load([header(items), served(items=items)])
        self.load([header([candidate("é" * 64, m.U64_MAX)])])
        self.load([header([])])
        for rows in [[header(items + [candidate("9")])], [header([candidate(), candidate()])],
                     [header(), served(items=[])], [header({})]]:
            with self.subTest(rows=rows), self.assertRaises(m.Refusal):
                self.load(rows)

    def test_input_line_row_byte_bounds(self):
        self.source.write_bytes(b" " * (m.MAX_INPUT_BYTES + 1))
        with self.assertRaisesRegex(m.Refusal, ""):
            m.load(self.source)
        for raw, code in [(b" " * (m.MAX_LINE_BYTES + 1) + b"\n", "line_bytes"),
                          (b"{}\n" * (m.MAX_ROWS + 1), "row_limit")]:
            self.source.write_bytes(raw)
            with self.assertRaises(m.Refusal) as caught:
                m.load(self.source)
            self.assertEqual(caught.exception.code, code)
        exact = m.encode(header())
        self.source.write_bytes(exact + b" " * (m.MAX_LINE_BYTES - len(exact)) + b"\n")
        m.load(self.source)
        # Exact row ceiling, with legal sparse episode numbers.
        self.load([header()] + [served(i) for i in range(1, m.MAX_ROWS)])

    def test_work_snapshot_output_and_outcome_bounds(self):
        rows = [header(), served(), feedback()]
        for name, limit, code in [("MAX_WORK", 1, "work_limit"),
                                  ("MAX_SNAPSHOT_BYTES", 1, "snapshot_bytes"),
                                  ("MAX_OUTPUT_BYTES", 1, "output_bytes")]:
            with self.subTest(name=name), patch.object(m, name, limit):
                self.refuses(rows, code)
        # Small injected limits exercise exact transition boundaries cheaply;
        # production constants remain fixed and have no CLI override.
        with patch.object(m, "MAX_OUTCOMES", 1):
            m.replay(self.load(rows))
            self.refuses(rows + [served(2), feedback(2)], "outcome_limit")
        loaded = self.load(rows)
        size = len(m.replay(loaded))
        with patch.object(m, "MAX_OUTPUT_BYTES", size):
            self.assertEqual(len(m.replay(loaded)), size)
        with patch.object(m, "MAX_OUTPUT_BYTES", size - 1):
            with self.assertRaises(m.Refusal) as caught:
                m.replay(loaded)
            self.assertEqual(caught.exception.code, "output_bytes")
        snap_size = len(m.encode(json.loads(m.replay(loaded))["snapshot"]))
        with patch.object(m, "MAX_SNAPSHOT_BYTES", snap_size):
            m.replay(loaded)
        with patch.object(m, "MAX_SNAPSHOT_BYTES", snap_size - 1):
            with self.assertRaises(m.Refusal):
                m.replay(loaded)

    def test_revision_history_survives_eviction_or_refuses_record_pressure(self):
        rows = [header([candidate("old", 2)]), served(items=[candidate("old", 2)])]
        rows += [served(i, [candidate("new")]) for i in range(2, 258)]
        result = json.loads(m.replay(self.load(rows)))
        self.assertEqual(result["snapshot"]["records"]["old"]["revision"], 2)
        self.refuses(rows + [served(258, [candidate("old", 1)])], "stale_revision")
        rows[0] = header([candidate("old", 1)])
        self.refuses(rows, "stale_revision")
        # Production-limit regression from independent review: old unscored
        # revision history must not disappear under distinct-record pressure.
        pressure = [header([candidate("old", 1)]), served(items=[candidate("old", 2)])]
        for i in range(2, 258):
            pressure.append(served(i, [candidate(f"r{i}-{j}") for j in range(8)]))
        self.refuses(pressure, "record_limit")
        self.refuses(pressure + [served(258, [candidate("old", 1)]),
                                 feedback(258, "old", 1)], "record_limit")
        with patch.object(m, "MAX_RECORDS", 2), patch.object(m, "MAX_EPISODES", 1):
            exact = [header(), served(items=[candidate("a"), candidate("b")])]
            m.replay(self.load(exact))
            self.refuses(exact + [served(2, [candidate("c")])], "record_limit")

    def test_atomic_output_and_input_aliases(self):
        output = self.root / "result"
        result = self.run_cli(wire([header(), served(), feedback(), feedback()]), "--output", output)
        self.assertEqual(result.returncode, 2)
        self.assertFalse(output.exists())
        output.write_bytes(b"preserve")
        result = self.run_cli(wire([header()]), "--output", output)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(output.read_bytes(), b"preserve")
        alias = self.root / "alias"
        alias.symlink_to(self.source)
        self.assertEqual(self.run_cli(wire([header()]), "--output", alias).returncode, 2)
        self.assertEqual(self.run_cli(wire([header()]), "--output", self.source).returncode, 2)
        output.unlink()
        raw = wire([header()])
        self.source.write_bytes(raw)
        with patch.object(m.os, "link", side_effect=FileExistsError):
            with self.assertRaises(OSError):
                m.publish(m.replay(self.load([header()])), output, self.source)
        self.assertFalse(output.exists())
        self.assertEqual(sorted(p.name for p in self.root.iterdir()), ["alias", "export.jsonl"])
        self.assertEqual(self.source.read_bytes(), raw)

    def test_refusal_does_not_echo_input_values(self):
        result = self.run_cli(wire([dict(header(), secret="SECRET_DO_NOT_ECHO")]))
        self.assertEqual(result.returncode, 2)
        self.assertNotIn(b"SECRET", result.stdout + result.stderr)
        self.assertEqual(json.loads(result.stderr), {"version": 1, "refusal": "schema"})


if __name__ == "__main__":
    unittest.main()

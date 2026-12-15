"""Coverage accounting controls. Run: python3 -m unittest discover -s crates/coglet-mock/tests -p 'test_router2*.py'."""
from pathlib import Path
import copy
import sys
from typing import Any
import json
import tempfile
import unittest
import xml.etree.ElementTree as ET

HERE = Path(__file__).resolve().parents[1]
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
import run_router2_conformance as gate


class Router2GateTests(unittest.TestCase):
    def test_manage_archive_inventory_rejects_missing_extra_and_duplicate_identity(self):
        from unittest.mock import patch
        original_glob = Path.glob
        current = ROOT / 'conformance/hub2'
        archive = ROOT / 'conformance/fixtures/hub0/conformance'
        for directory, removed, added in (
            (current, 'manage-traversal', None),
            (archive, 'git-push-activate', None),
            (current, None, 'unexpected-case'),
            (current, None, 'debug-traversal'),
        ):
            with self.subTest(directory=directory, removed=removed, added=added):
                def altered_glob(path, pattern):
                    paths = list(original_glob(path, pattern))
                    if path == directory and pattern == '*.json':
                        paths = [p for p in paths if p.stem != removed]
                        if added:
                            paths.append(path / (added + '.json'))
                    return iter(paths)
                with patch.object(Path, 'glob', altered_glob):
                    with self.assertRaises(ValueError):
                        gate.inventory()

    def test_router_responder_alias_matrix_is_exact_and_reproducible(self):
        import importlib.util
        from unittest.mock import patch
        spec = importlib.util.spec_from_file_location('router_clock_inputs', HERE / 'generate_router2_router_clock_cases.py')
        assert spec is not None and spec.loader is not None
        model = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(model)
        expected = {f'refusal-router-alias-{m}-{c}' for m in ('read', 'write', 'pause', 'step')
                    for c in ('before-cutoff', 'cutoff', 'missing-clock')}
        with tempfile.TemporaryDirectory(prefix='router-clock-reproduce-') as directory:
            with patch.object(model, 'ROOT', Path(directory)):
                names = model.generate()
            self.assertEqual(set(names), expected)
            for name in names:
                relative = Path(f'conformance/hub2/{name}.json')
                self.assertEqual((Path(directory) / relative).read_bytes(), (ROOT / relative).read_bytes())
                body = json.loads((ROOT / relative).read_text())
                self.assertEqual(len(body['steps']), 6)
                first, canonical, health = (body['steps'][i]['send'] for i in (0, 2, 4))
                self.assertEqual({**first, 'method': first['method'].replace('debug.', 'manage.')}, canonical)
                self.assertEqual(body['steps'][1]['match']['error.code'],
                                 'permission_denied' if name.endswith('before-cutoff') else 'invalid_argument')
                self.assertEqual(body['steps'][3]['match']['error.code'], 'permission_denied')
                self.assertEqual(health['method'], 'hub.health')
                self.assertEqual(body['steps'][5]['match']['result'], {})
        active, pending = gate.inventory()
        self.assertTrue(expected <= set(active))
        self.assertNotIn('removed-method-and-version-refusal', pending)

    def assert_method_refusal(self, body):
        request = body['steps'][-2]['send']
        self.assertEqual(body['steps'][-1], dict(match={
            'type': 'error', 'correlation_id': request['correlation_id'],
            'error.code': 'invalid_argument', 'error.message': 'invalid_argument',
            'error.retryable': False}, within_ms=2000))

    def report(self, rows):
        f = tempfile.NamedTemporaryFile(suffix=".xml", delete=False)
        f.close()
        self.addCleanup(Path(f.name).unlink)
        suite = ET.Element("testsuite")
        for backend, name, result in rows:
            case = ET.SubElement(suite, "testcase", classname=backend + ".hub2", name=name)
            if result:
                ET.SubElement(case, result)
        ET.ElementTree(suite).write(f.name)
        return Path(f.name)

    def test_report_requires_exact_product_and_no_failure_or_skip(self):
        rows: list[tuple[str, str, str | None]] = [(b, n, None) for b in gate.BACKENDS for n in ("a", "b")]
        self.assertEqual(gate.verify_report(self.report(rows), ("a", "b")), 4)
        mutants = [rows[:-1], rows + [rows[0]], rows[:-1] + [rows[0]], [("foreign", n, s) for _, n, s in rows]]
        for tag in ("skipped", "failure", "error"):
            mutant = copy.deepcopy(rows)
            mutant[0] = (*mutant[0][:2], tag)
            mutants.append(mutant)
        for mutant in mutants:
            with self.subTest(rows=mutant), self.assertRaises(ValueError):
                gate.verify_report(self.report(mutant), ("a", "b"))

    def test_pressure_inputs_are_independent_and_regenerate_wire_case(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location('pressure_inputs', ROOT / 'crates/coglet-runtime/tools/generate_router2_boundary_cases.py')
        assert spec is not None and spec.loader is not None
        inputs = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(inputs)
        expected = inputs.expected(b'data-only generator control, not native proof', 'native-queue-backpressure')
        rows = expected['pressure']['admissions']
        self.assertEqual(len(rows), 255)
        ids = [row['request']['correlation_id'] for row in rows]
        mids = [row['request']['params']['message']['id'] for row in rows]
        self.assertEqual(len(set(ids + mids + [inputs.cid(inputs.HOLD), inputs.cid(inputs.INBOX)])), 512)
        full = expected['pressure']['full_receiver']
        self.assertEqual(full['pending'], [inputs.cid(inputs.HOLD)] + ids)
        self.assertEqual(len(full['operations']), 258)
        self.assertEqual(len(full['messages']), 255)
        self.assertEqual(len(expected['pressure']['hashes']), 256)
        self.assertEqual(len(set(expected['pressure']['hashes'])), 256)
        self.assertEqual(expected['manifest']['budgets']['wall_time_us'], 8000000)
        for i, row in enumerate(rows):
            request = row['request']
            self.assertEqual(request['timeout_ms'], 2000)
            self.assertEqual(row['saved']['request'], request)
            self.assertEqual(row['saved']['intent'], inputs.native.intent(request))
            self.assertEqual(full['messages'][mids[i]], inputs.native.sha(inputs.native.wire.encode(request['params']['message'])))
            line = bytes.fromhex(row['line'])
            self.assertEqual(line.count(b'\n'), 1)
            self.assertEqual(json.loads(line), dict(**request['params']['message'], index=i))
        from unittest.mock import patch
        with tempfile.TemporaryDirectory() as directory, patch.object(inputs, 'ROOT', Path(directory)):
            inputs.generate()
            for name in (inputs.CASE, 'native-queue-backpressure'):
                relative = Path('conformance/hub2') / (name + '.json')
                self.assertEqual((Path(directory) / relative).read_bytes(), (ROOT / relative).read_bytes())

    def test_full_legacy_inventory_and_explicit_pending(self):
        active, pending = gate.inventory()
        self.assertEqual(len(active), 147)
        self.assertEqual(pending, [])  # full acceptance: nothing pending
        self.assertIn("original-actor-ticket-receipt-reopen", active)
        self.assertNotIn("original-actor-ticket-receipt-reopen", pending)
        self.assertNotIn("queue-backpressure", pending)
        self.assertNotIn("inbox-boundary-queued", pending)
        for migrated in ("pause-single-step", "single-step-requires-pause", "lifecycle-start-stop"):
            self.assertNotIn(migrated, pending)
        self.assertNotIn("git-push-activate", pending)
        self.assertNotIn("all-method-positive-relay-and-exact-grants", pending)
        self.assertNotIn("presence-2.1", pending)

    def test_publication_lane_promotes_every_remaining_group_with_no_skip_path(self):
        data = json.loads((HERE / "router2-coverage.json").read_text())
        self.assertEqual(data["additional_pending"], [])
        self.assertTrue(all(r["status"] == "implemented" for r in data["legacy_cases"].values()))
        lane = gate.publication_lane_cases(data)
        self.assertEqual(lane, sorted(p.stem for p in (ROOT / "conformance/hub2-publication").glob("*.json")))
        self.assertEqual(len(lane), 5)
        for name in ("git-push-activate", "publish-rewrite-failure-no-promotion",
                     "publish-rewrite-record-and-replay", "publish-rewrite-substitution-rejected"):
            self.assertEqual(data["legacy_cases"][name]["lane"], "hub2-publication")
        self.assertEqual(data["additional_implemented"]["signed-patch-build-provenance-replay"], ["protected-initial-deploy"])
        # The publication lane and the hub2 suite are disjoint accounting domains.
        self.assertTrue(set(lane).isdisjoint(gate.inventory()[0]))
        import run_router2_publication as publication
        self.assertEqual(sorted(publication.CASES), lane)

    def test_publication_lane_inventory_drift_is_rejected(self):
        original = json.loads((HERE / "router2-coverage.json").read_text())
        edits = (
            lambda m: m["legacy_cases"]["publish-rewrite-substitution-rejected"].update(additional_replacements=[]),
            lambda m: m["additional_implemented"].update({"signed-patch-build-provenance-replay": []}),
            lambda m: m["additional_implemented"].update({"signed-patch-build-provenance-replay": ["nonexistent"]}),
            lambda m: m["legacy_cases"]["git-push-activate"].pop("lane"),
            lambda m: m["legacy_cases"]["git-push-activate"].update(status="pending"),
            lambda m: m["legacy_cases"]["publish-rewrite-record-and-replay"].update(replacement="patch-hash-mismatch"),
            lambda m: m["legacy_cases"]["publish-rewrite-failure-no-promotion"].update(additional_replacements=["nonexistent"]),
            lambda m: m.update(additional_implemented=[]),
        )
        for index, edit in enumerate(edits):
            mutant = copy.deepcopy(original)
            edit(mutant)
            with self.subTest(index=index), self.assertRaises(ValueError):
                gate.publication_lane_cases(mutant)

    def test_full_runner_requires_publication_lane_for_exit_zero(self):
        import subprocess
        from unittest.mock import patch
        calls = []
        class Done:
            stdout = ""
        def fake_run(cmd, **kw):
            calls.append(cmd)
            if "--message-format=json" in cmd:
                exe = Path(tempfile.mkdtemp()) / "router2_installed"
                exe.write_bytes(b"x")
                done = Done()
                done.stdout = json.dumps({"reason": "compiler-artifact", "target": {"name": "promotion"},
                                          "executable": str(exe)}) + "\n"
                return done
            return Done()
        counter = Path(tempfile.mkdtemp()) / "counter.wasm"
        counter.write_bytes(b"\0")
        names = gate.inventory()[0]
        def fake_verify(report, expected):
            return 2 * len(expected)
        lane = []
        import run_router2_publication as publication
        def fake_lane(evidence):
            lane.append(evidence)
            return 10
        for argv, lane_calls, code in ((["--no-build"], 1, 0), (["--no-build", "--no-publication"], 0, 2)):
            lane.clear()
            with patch.object(gate.subprocess, "run", side_effect=fake_run), \
                    patch.object(gate, "verify_report", side_effect=fake_verify), \
                    patch.object(publication, "run", side_effect=fake_lane), \
                    patch.dict(gate.os.environ, {"COGLET_COUNTER_WASM": str(counter)}), \
                    patch.object(gate.sys, "argv", ["run_router2_conformance.py", *argv]):
                self.assertEqual(gate.main(), code, argv)
            self.assertEqual(len(lane), lane_calls, argv)

    def test_inventory_rejects_status_replacement_and_group_identity_drift(self):
        from unittest.mock import patch
        original = json.loads((HERE / "router2-coverage.json").read_text())
        mutants = []
        for field, value in (("status", "skip"), ("replacement", "other")):
            mutant = copy.deepcopy(original)
            mutant["legacy_cases"]["enroll-reconnect"][field] = value
            mutants.append(mutant)
        for value in (["duplicate", "duplicate"], ["enroll-reconnect"], [None], "not-an-array"):
            mutant = copy.deepcopy(original)
            mutant["additional_pending"] = value
            mutants.append(mutant)
        for mutant in mutants:
            with self.subTest(mutant=mutant), patch.object(gate.json, "loads", return_value=mutant), self.assertRaises(ValueError):
                gate.inventory()

    def test_replacement_and_supplemental_identities_cannot_hide_acceptance(self):
        from unittest.mock import patch
        original = json.loads((HERE / "router2-coverage.json").read_text())
        mutants = []
        for field, value in (("supplemental_cases", ["patch-staging-retry", "patch-staging-retry"]),
                             ("supplemental_cases", ["patch-hash-mismatch"]),
                             ("supplemental_cases", "not-a-list"),
                             ("supplemental_cases", [None])):
            mutant = copy.deepcopy(original)
            mutant[field] = value
            mutants.append(mutant)
        mutant = copy.deepcopy(original)
        mutant["legacy_cases"]["git-bundle-hash-mismatch"]["replacement"] = "patch-invalid-signature"
        mutants.append(mutant)
        for mutant in mutants:
            with self.subTest(mutant=mutant), patch.object(gate.json, "loads", return_value=mutant), self.assertRaises(ValueError):
                gate.inventory()

    def test_additional_groups_cannot_disappear_overlap_or_hide_missing_cases(self):
        from unittest.mock import patch
        original = json.loads((HERE / "router2-coverage.json").read_text())
        group = "original-actor-ticket-receipt-reopen"
        mutants = []
        for value in ([], {group: []}, {group: [None]}, {group: group},
                      {group: [group, group]}, {group: ["patch-staging-retry"]},
                      {group: ["nonexistent"]}, {"unapproved-group": [group]}):
            mutant = copy.deepcopy(original)
            mutant["additional_implemented"] = value
            mutants.append(mutant)
        for edit in (lambda m: m["additional_pending"].append(group),
                     lambda m: m["additional_implemented"].pop("signed-patch-build-provenance-replay"),
                     lambda m: m["legacy_cases"]["git-push-activate"].update(replacement="protected-nonexistent"),
                     lambda m: m["legacy_cases"]["publish-rewrite-failure-no-promotion"].pop("additional_replacements")):
            mutant = copy.deepcopy(original)
            edit(mutant)
            mutants.append(mutant)
        for mutant in mutants:
            with self.subTest(mutant=mutant), patch.object(gate.json, "loads", return_value=mutant), self.assertRaises(ValueError):
                gate.inventory()

    def test_patch_inputs_are_reproducible_independent_signed_wire_inputs(self):
        import importlib.util
        from unittest.mock import patch
        path = ROOT / "crates/coglet-runtime/tools/generate_router2_patch_cases.py"
        spec = importlib.util.spec_from_file_location("router2_patch_inputs", path)
        assert spec is not None and spec.loader is not None
        generator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(generator)
        with tempfile.TemporaryDirectory(prefix="router2-reproduce-") as directory:
            destination = Path(directory)
            with patch.object(generator, "ROOT", destination):
                generator.generate()
            for generated in destination.rglob("*.json"):
                relative = generated.relative_to(destination)
                self.assertEqual(generated.read_bytes(), (ROOT / relative).read_bytes(), str(relative))
        data = json.loads((ROOT / "conformance/hub2/patch-staging-retry.json").read_text())
        sends = [step["send"] for step in data["steps"] if "send" in step]
        requests = [s for s in sends if "method" in s]
        self.assertEqual(requests[0], requests[1])
        self.assertGreater(requests[0]["params"]["size"], 65536)
        self.assertTrue(all(s["method"] == "manage.patch" for s in requests))
        for name in ("patch-hash-mismatch", "patch-offset-gap"):
            data = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
            self.assertEqual(data["steps"][-1], {"expect_close": True, "within_ms": 2000})

    def test_tail_inputs_are_reproducible_independent_jsonl(self):
        import importlib.util
        from unittest.mock import patch
        path = ROOT / "crates/coglet-runtime/tools/generate_router2_tail_cases.py"
        spec = importlib.util.spec_from_file_location("router2_tail_inputs", path)
        assert spec is not None and spec.loader is not None
        generator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(generator)
        with tempfile.TemporaryDirectory(prefix="router2-tail-reproduce-") as directory:
            destination = Path(directory)
            with patch.object(generator, "ROOT", destination):
                generator.generate()
            for generated in destination.rglob("*.json"):
                relative = generated.relative_to(destination)
                self.assertEqual(generated.read_bytes(), (ROOT / relative).read_bytes(), str(relative))
        credit = json.loads((ROOT / "conformance/hub2/tail-cumulative-credit.json").read_text())
        sends = [s["send"] for s in credit["steps"] if "send" in s]
        self.assertEqual([s.get("bytes") for s in sends if s.get("type") == "credit"], [7, 41, 65536])
        self.assertTrue(all(s.get("method") != "manage.tail_log" or "finish" not in step
                            for step in credit["steps"] for s in [step.get("send", {})]))
        deny = json.loads((ROOT / "conformance/hub2/tail-foreign-actor.json").read_text())
        self.assertEqual(deny["steps"][-1]["match"]["error.code"], "permission_denied")

    def test_manage_inputs_are_reproducible_current_names_with_independent_state(self):
        import importlib.util
        from unittest.mock import patch
        path = ROOT / "crates/coglet-runtime/tools/generate_router2_manage_cases.py"
        spec = importlib.util.spec_from_file_location("router2_manage_inputs", path)
        assert spec is not None and spec.loader is not None
        generator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(generator)
        with tempfile.TemporaryDirectory(prefix="router2-manage-reproduce-") as directory:
            destination = Path(directory)
            with patch.object(generator, "ROOT", destination):
                generator.generate()
            generated = sorted(destination.rglob("*.json"))
            self.assertEqual(len(generated), 65)  # previous 56 plus nine independent authority vectors
            for item in generated:
                relative = item.relative_to(destination)
                self.assertEqual(item.read_bytes(), (ROOT / relative).read_bytes(), str(relative))
        expected = json.loads((ROOT / "crates/coglet-runtime/examples/support/router2-manage-expected.json").read_text())
        # The Python Git-tree hash must be non-trivially different after one applied write.
        self.assertNotEqual(expected["hashes"]["initial"], expected["hashes"]["written"])
        for name, state in expected["cases"].items():
            applied = bool(state["operations"])
            self.assertEqual(state["hash"] != expected["hashes"]["initial"], applied, name)
            self.assertEqual(state["pending"], [], name)
            body = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
            methods = {s["send"]["method"] for s in body["steps"] if "send" in s}
            if name.startswith("runtime-"):
                self.assertLessEqual(methods, {"manage.read", "manage.write", "debug.read", "debug.write",
                                               "debug.pause", "debug.step", "manage.pause", "manage.step", "hub.git.push", "hub.git.fetch", "hub.git.refs"})
                continue  # historical/alias requests intentionally are not canonical new-client inputs
            self.assertLessEqual(methods, {"manage.read", "manage.write", "hub.status", "hub.inbox", "manage.step", "hub.install"}
                                 | ({"hub.receipt"} if name.startswith("sender-") else set()), name)
            self.assertFalse(any("debug" in m for m in methods), name)
            for step in body["steps"]:
                request = step.get("send")
                if request and request["method"] in ("manage.write", "hub.inbox"):
                    self.assertNotIn("context", request, name)  # actor/ticket belong in params
                    self.assertIn("actor", request["params"], name)
                elif request:
                    self.assertIn("actor", request["context"], name)
        # Denials expect the unchanged baseline, not an observed-reply-derived state.
        for name in ("manage-read-actor-isolation", "manage-read-grant-is-not-write",
                     "manage-write-stale-snapshot", "manage-write-path-limits"):
            self.assertEqual(expected["cases"][name]["operations"], {}, name)
            self.assertEqual(expected["cases"][name]["hash"], expected["hashes"]["initial"], name)
        self.assertEqual([m["error.code"] for m in (s["match"] for s in json.loads(
            (ROOT / "conformance/hub2/manage-write-path-limits.json").read_text())["steps"] if "match" in s)
            if "error.code" in m], ["permission_denied"] * 3)

    def test_runtime_refusal_clocks_and_canonical_original_write_are_explicit(self):
        active, pending = gate.inventory()
        self.assertNotIn("removed-method-and-version-refusal", pending)
        names = {n for n in active if n.startswith("runtime-")}
        self.assertEqual(len(names), 29)
        expected = json.loads((ROOT / "crates/coglet-runtime/examples/support/router2-manage-expected.json").read_text())
        for name in names:
            body = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
            want = expected['cases'][name]
            if name.endswith(('cutoff', 'missing-clock')) and not name.endswith('before-cutoff') or name.startswith('runtime-removed-'):
                self.assert_method_refusal(body)
                self.assertEqual(want['receiver']['operations'], {})
                self.assertEqual(want['files'], want['base_files'])
        name = 'runtime-alias-write-canonical-retry'
        want = expected['cases'][name]
        body = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
        sends = [s['send'] for s in body['steps'] if 'send' in s]
        self.assertEqual([r['method'] for r in sends[:2]], ['debug.write', 'manage.write'])
        self.assertEqual(dict(sends[0], method='manage.write'), sends[1])
        self.assertEqual(len(want['receiver']['operations']), 1)
        original = want['receiver']['operations'][sends[0]['correlation_id']]
        self.assertEqual(original['request'], sends[1])
        self.assertEqual(original['scope']['method'], 'manage.write')
        self.assertTrue(all(a['method'] == 'manage.write' for a in want['audit']))
        self.assertEqual(len(want['audit']), 2)

    def test_alias_authority_cases_keep_original_scope_and_native_canonical_custody(self):
        expected = json.loads((ROOT / 'crates/coglet-runtime/examples/support/router2-manage-expected.json').read_text())
        suffixes = ('read', 'write', 'pause', 'step')
        denied = []
        for suffix in suffixes:
            for scope in ('actor-isolation', 'ended-ticket', 'missing-ticket', 'read-only-actor'):
                if suffix == 'read' and scope == 'read-only-actor':
                    continue
                name = f'runtime-alias-{suffix}-{scope}'
                denied.append(name)
                body = json.loads((ROOT / f'conformance/hub2/{name}.json').read_text())
                sends = [step['send'] for step in body['steps'] if 'send' in step]
                self.assertEqual([r['method'] for r in sends], ['debug.' + suffix, 'manage.' + suffix, 'manage.read'])
                self.assertEqual(dict(sends[0], method='manage.' + suffix), sends[1])
                where = sends[0]['params'] if suffix == 'write' else sends[0]['context']
                self.assertEqual(where['actor'], expected['foreign_actor'] if scope == 'read-only-actor' else expected['target'])
                if scope == 'actor-isolation':
                    self.assertEqual(where['ticket'], '77' * 16)
                elif scope == 'ended-ticket':
                    self.assertEqual(where['ticket'], '88' * 16)
                else:
                    self.assertNotIn('ticket', where)
                matches = [s['match'] for s in body['steps'] if 'match' in s]
                self.assertEqual([m['error.code'] for m in matches[:2]], ['permission_denied'] * 2)
                want = expected['cases'][name]
                self.assertEqual(want['operations'], {})
                self.assertEqual(want['audit'], [])
                self.assertEqual(want['changes'], [])
                self.assertEqual(want['files'], want['base_files'])
        self.assertEqual(len(denied), 15)
        import importlib.util
        spec = importlib.util.spec_from_file_location('native_alias_model', ROOT / 'crates/coglet-runtime/tools/generate_router2_native_cases.py')
        assert spec is not None and spec.loader is not None
        model = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(model)
        want = model.expected('native-alias-pause-step-canonical-retry', b'component model control only')
        self.assertEqual(want['steps'], 1)
        self.assertEqual(len(want['records']), 1)
        self.assertEqual(want['records'][0]['event']['kind'], 'runtime.manage_step')
        self.assertEqual(len(want['receiver']['operations']), 2)
        self.assertEqual(len(want['receiver']['audit']), 4)
        self.assertEqual(want['managed']['operations'].keys(), {model.cid(0x10)})
        for op in want['receiver']['operations'].values():
            self.assertIn(op['scope']['method'], ('manage.pause', 'manage.step'))
            self.assertEqual(op['request']['method'], op['scope']['method'])
            self.assertEqual(op['intent'], model.intent(op['request']))
        self.assertTrue(all('debug' not in a['method'] for a in want['receiver']['audit']))

    def test_inbox_original_identity_and_wake_are_independently_expected(self):
        expected = json.loads((ROOT / "crates/coglet-runtime/examples/support/router2-manage-expected.json").read_text())
        for name in ("manage-inbox-durable-dedup", "manage-inbox-conflicting-id"):
            want = expected["cases"][name]
            self.assertEqual(len(want["operations"]), 1)
            self.assertEqual(len(want["messages"]), 1)
            self.assertEqual(len(want["router_queue"]), 1)
            self.assertEqual(want["router_next_ordinal"], 2)
            wake = want["router_queue"][0][1]
            self.assertEqual(wake["seq"], 1)
            self.assertEqual(wake["payload"], {"index": 0, "id": "ff" * 16})
            line = bytes.fromhex(want["files"]["/data/inbox.jsonl"]).decode()
            self.assertEqual(len(line.splitlines()), 1)
            msg = json.loads(line)
            self.assertEqual(msg["event"]["payload"]["text"], "hello\nworld λ")
            self.assertEqual(msg["index"], 0)

    def test_refusal_vectors_are_reproducible_in_completed_refusal_group(self):
        import importlib.util
        from unittest.mock import patch
        path = HERE / "generate_router2_refusal_cases.py"
        spec = importlib.util.spec_from_file_location("router2_refusal_inputs", path)
        assert spec is not None and spec.loader is not None
        generator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(generator)
        with tempfile.TemporaryDirectory(prefix="router2-refusal-reproduce-") as directory:
            destination = Path(directory)
            with patch.object(generator, "ROOT", destination):
                names = generator.generate()
            self.assertEqual(len(names), 9)
            for name in names:
                relative = Path(f"conformance/hub2/{name}.json")
                self.assertEqual((destination / relative).read_bytes(), (ROOT / relative).read_bytes())
        active, pending = gate.inventory()
        self.assertTrue(set(names) <= set(active))
        self.assertNotIn("removed-method-and-version-refusal", pending)
        # Removed-Git vectors are refusals; activation is qualified by the protected lane.
        self.assertNotIn("git-push-activate", pending)
        re_enroll = json.loads((ROOT / "conformance/hub2/refusal-version-reenroll-obsolete.json").read_text())
        requests = [s["send"] for s in re_enroll["steps"] if "send" in s]
        self.assertEqual([s["method"] for s in requests],
                         ["hub.enroll", "hub.health", "hub.enroll", "hub.health"])
        self.assertEqual(requests[0]["params"]["offer"]["versions"], ["1.0"])
        self.assertEqual(requests[2]["params"]["offer"]["versions"], ["2.0"])
        for name in names:
            body = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
            sends = [s["send"] for s in body["steps"] if "send" in s]
            if name.startswith("refusal-removed-"):
                self.assert_method_refusal(body)
                self.assertEqual(sum(s.get("method", "").startswith("hub.git.") for s in sends), 1)
            else:
                self.assertTrue(all(s["method"] in ("hub.enroll", "hub.health") for s in sends))

    def test_installed_signed_cases_reproduce_and_observe_each_refusal_before_recovery(self):
        import importlib.util
        path = ROOT / "crates/coglet-runtime/tools/generate_router2_installed_cases.py"
        spec = importlib.util.spec_from_file_location("router2_installed_inputs", path)
        assert spec is not None and spec.loader is not None
        generator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(generator)
        with tempfile.TemporaryDirectory(prefix="router2-installed-reproduce-") as directory:
            destination = Path(directory)
            fixtures = destination / "hub2"
            fixtures.mkdir()
            output = destination / "expected.json"
            generator.generate(fixtures, output)
            self.assertEqual(output.read_bytes(), (ROOT / "crates/coglet-runtime/examples/support/router2-installed-expected.json").read_bytes())
            self.assertEqual(len(list(fixtures.glob("*.json"))), 5)
            for generated in fixtures.glob("*.json"):
                self.assertEqual(generated.read_bytes(), (ROOT / "conformance/hub2" / generated.name).read_bytes())
        expected = json.loads((ROOT / "crates/coglet-runtime/examples/support/router2-installed-expected.json").read_text())
        active, pending = gate.inventory()
        for name, state in expected["cases"].items():
            self.assertIn(name, active)
            for count in state["reopen_after"]:
                self.assertIn(str(count), state["checkpoints"])
            body = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
            terminals = [s["match"] for s in body["steps"] if "match" in s and s["match"]["type"] in ("reply", "error")]
            # All terminal operations after installation, not only a final state,
            # have an independent expected SQL and ORIGINAL-WAL observation.
            self.assertEqual(set(state["checkpoints"]), {str(n) for n in range(2, len(terminals)+1)})
            previous_ids = set()
            for n in range(2, len(terminals)+1):
                checkpoint = state["checkpoints"][str(n)]
                if isinstance(checkpoint, str):
                    checkpoint = state["states"][checkpoint]
                ids = {o["operation_id"] for o in checkpoint["operations"]}
                self.assertLessEqual(previous_ids, ids)
                previous_ids = ids
                failed = [o for o in checkpoint["operations"] if o["receipt"]["state"] == "failed"]
                for op in failed:
                    self.assertEqual(op["receipt"]["step"], None)
                    self.assertEqual(op["receipt"]["error"], {"code":"conflict","message":"Router code application refused","retryable":False})
                    self.assertNotIn(op["operation_id"], {r["operation_id"] for r in checkpoint["revisions"]})
            self.assertEqual(len(state["staging"]), 1)
            self.assertEqual(state["staging"][0]["files"], state["root_files"])
        for legacy in ("fetch-published-identical", "fetch-published-older", "fetch-published-equal-conflict", "fetch-published-catch-up"):
            self.assertNotIn(legacy, pending)
        for name in ("git-push-activate", "signed-patch-build-provenance-replay"):
            self.assertNotIn(name, pending)
        self.assertNotIn("queued-revocation-and-crash-atomicity", pending)
        self.assertNotIn("saturated-stream-control-fairness", pending)

    def test_original_receipt_matrix_keeps_independent_authority_and_every_checkpoint(self):
        name = 'original-actor-ticket-receipt-reopen'
        global_state = json.loads((ROOT / 'crates/coglet-runtime/examples/support/router2-installed-expected.json').read_text())
        state = global_state['cases'][name]
        body = json.loads((ROOT / f'conformance/hub2/{name}.json').read_text())
        # Only post-wire fixture completion may use the extended oracle budget.
        # Wire deadlines and terminal/credit windows retain their original bounds.
        self.assertEqual(body['timeout_ms'], 120000)
        self.assertEqual({s['send']['timeout_ms'] for s in body['steps']
                          if 'method' in s.get('send', {})}, {10000})
        self.assertEqual({s['within_ms'] for s in body['steps'] if 'match' in s}, {4000})
        for other in global_state['cases'].keys() - {name}:
            fixture = json.loads((ROOT / f'conformance/hub2/{other}.json').read_text())
            self.assertEqual(fixture['timeout_ms'], 30000)
        states = list(state['states'].values())
        self.assertEqual(len(states), 4)  # installed base, delta, method expiry, ticket end
        initial = state['states'][state['checkpoints']['2']]['authority']
        context = state['install_request']['context']
        self.assertEqual(context['actor'], global_state['target'])
        self.assertTrue(context['ticket'])
        scopes = initial['scopes']
        self.assertEqual(len(scopes), 32)  # four contexts × two targets × four methods
        self.assertEqual(len({(r['actor'], r['ticket']) for r in scopes}), 4)
        self.assertEqual(len({r['target'] for r in scopes}), 2)
        self.assertEqual(initial['ended_tickets'], [])
        # The original method expires under the SAME original context while its
        # receipt grant stays live. A foreign context cannot mask this branch.
        expired = next(s['authority'] for s in states if s['authority']['now'] > global_state['now'] and not s['authority']['ended_tickets'])
        self.assertEqual(expired['scopes'], scopes)
        for row in scopes:
            original = (row['actor'], row['ticket'], row['target']) == (context['actor'], context['ticket'], global_state['target'])
            self.assertEqual(int(row['expires']) <= expired['now'], original and row['method'] in ('manage.patch', 'hub.install'))
        self.assertEqual(state['authority']['ended_tickets'], [context])
        self.assertEqual(len(state['authority']['scopes']), 24)
        self.assertEqual(len(state['reopen_after']), 3)
        requests = [s['send'] for s in body['steps'] if 'send' in s and 'method' in s['send']]
        mutations = [r for r in requests if r['method'] == 'manage.patch']
        self.assertEqual(len(mutations), 3)  # root, delta, exact original delta retry
        self.assertEqual(mutations[1], mutations[2])
        self.assertTrue(all(r['context'] == context for r in mutations))
        errors = [s['match']['error'] for s in body['steps'] if 'match' in s and 'error' in s['match']]
        self.assertEqual({e['code'] for e in errors}, {'not_found', 'permission_denied'})
        self.assertTrue(all(e == dict(code=e['code'], message=e['code'], retryable=False) for e in errors))

    def test_native_lifecycle_cases_reproduce_with_independent_counter_expectations(self):
        import importlib.util
        from unittest.mock import patch
        path = ROOT / "crates/coglet-runtime/tools/generate_router2_native_cases.py"
        spec = importlib.util.spec_from_file_location("router2_native_inputs", path)
        assert spec is not None and spec.loader is not None
        generator = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(generator)
        with tempfile.TemporaryDirectory(prefix="router2-native-reproduce-") as directory:
            destination = Path(directory)
            with patch.object(generator, "ROOT", destination):
                generator.generate()
            generated = sorted(destination.rglob("*.json"))
            self.assertEqual(len(generated), 6)
            for item in generated:
                relative = item.relative_to(destination)
                self.assertEqual(item.read_bytes(), (ROOT / relative).read_bytes(), str(relative))
        allowed = {"hub.start", "hub.stop", "hub.status", "manage.pause", "manage.step", "manage.read"}
        for name in generator.CASES:
            body = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
            sends = [s["send"] for s in body["steps"] if "send" in s and s["send"].get("version") != "local-2"]
            self.assertLessEqual({s["method"] for s in sends},
                                 allowed | ({"debug.pause", "debug.step"} if name == "native-alias-pause-step-canonical-retry"
                                    else {"hub.receipt"} if name == "sender-native-pause-step-receipt" else set()), name)
            for request in sends:
                self.assertIn("actor", request["context"], name)
                if name != "native-alias-pause-step-canonical-retry":
                    self.assertNotIn("debug", request["method"], name)
            # Wasm-dependent hashes/ids must not be baked into committed wire cases.
            self.assertNotIn("snapshot_hash", json.dumps(body), name)
            self.assertNotIn("live_tree", json.dumps(body), name)
        wasm = b"\0asm\x01\0\0\0"
        other = wasm + b"\0\x01"
        pause = generator.expected("native-pause-single-step", wasm)
        guard = generator.expected("native-single-step-requires-pause", wasm)
        life = generator.expected("native-lifecycle-start-stop", wasm)
        self.assertEqual((pause["steps"], guard["steps"], life["steps"]), (2, 1, 0))
        self.assertNotEqual(pause["code_revision"], generator.expected("native-pause-single-step", other)["code_revision"])
        # Counter semantics: one wake event per step, ordered compact log bytes, strictly chained audit.
        self.assertEqual(bytes.fromhex(pause["files"]["/data/count"]), b"2")
        self.assertEqual(bytes.fromhex(pause["files"]["/logs/events.jsonl"]).decode(),
                         '{"fields":{},"level":"info","message":"count=1"}\n{"fields":{},"level":"info","message":"count=2"}\n')
        self.assertEqual([r["event"]["seq"] for r in pause["records"]], [0, 1])
        self.assertEqual(len({r["seed"] for r in pause["records"]}), 2)
        self.assertEqual(len(pause["receiver"]["audit"]), 6)  # pause + two steps, each queued then applied
        self.assertEqual(pause["receiver"]["audit"][2]["after_hash"], pause["receiver"]["audit"][3]["before_hash"])
        self.assertEqual(pause["receiver"]["audit"][-1]["after_hash"], pause["snapshot_hash"])
        self.assertTrue(pause["managed"]["running"] and pause["managed"]["paused"])
        # The unpaused step is a pure rejection: one pause/step pair, no ledger row for the conflict.
        self.assertEqual(len(guard["conflicts"]), 1)
        self.assertNotIn(guard["conflicts"][0], guard["receiver"]["operations"])
        self.assertEqual(len(guard["receiver"]["operations"]), 2)
        self.assertEqual(bytes.fromhex(guard["files"]["/data/count"]), b"1")
        self.assertEqual(life["records"], [])
        self.assertNotIn("/data/count", life["files"])
        self.assertEqual(life["files"], life["install_files"])
        self.assertFalse(life["managed"]["running"])
        self.assertEqual(sorted(o["scope"]["method"] for o in life["managed"]["operations"].values()), ["hub.start", "hub.stop"])
        self.assertEqual(life["managed"]["recovery"]["scope"]["method"], "hub.start")
        for state in (pause, guard, life):
            self.assertEqual(state["receiver"]["pending"], [])
            self.assertEqual(state["managed"]["operations"].keys() & state["receiver"]["operations"].keys(), set())

    def test_action_and_caps_inputs_reproduce_without_hiding_error_contract_gap(self):
        import importlib.util
        from unittest.mock import patch
        for kind in ('action', 'caps'):
            path = ROOT / f'crates/coglet-runtime/tools/generate_router2_{kind}_cases.py'
            spec = importlib.util.spec_from_file_location(f'router2_{kind}_inputs', path)
            assert spec is not None and spec.loader is not None
            generator = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(generator)
            with tempfile.TemporaryDirectory(prefix=f'router2-{kind}-reproduce-') as directory:
                destination = Path(directory)
                root = generator if kind == 'action' else generator.native
                with patch.object(root, 'ROOT', destination):
                    generator.generate()
                outputs = list(destination.rglob('*.json'))
                self.assertEqual(len(outputs), 2 if kind == 'caps' else 1)
                for generated in outputs:
                    self.assertEqual(generated.read_bytes(), (ROOT / generated.relative_to(destination)).read_bytes())
        active, pending = gate.inventory()
        self.assertIn('action-expired-current', active)
        self.assertNotIn('action-expired', pending)
        self.assertIn('native-start-missing-capability', active)
        self.assertNotIn('start-missing-capability', pending)  # required grant is typed permission_denied
        path = ROOT / 'crates/coglet-runtime/tools/generate_router2_action_cases.py'
        spec = importlib.util.spec_from_file_location('action_model', path)
        assert spec is not None and spec.loader is not None
        model = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(model)
        want = model.expected(b'\0asm\x01\0\0\0')
        self.assertEqual(len(want['receiver']['rejected_actions']), 2)
        for row in want['receiver']['rejected_actions'].values():
            self.assertEqual(row['accept']['error']['message'], 'Runtime deadline expired before admission')
        self.assertLess(want['live_deadline'], want['router_wall_seconds'])
        self.assertEqual(len(want['checkpoints']), 5)

    def test_required_grant_case_is_exact_and_active(self):
        import tomllib
        name = 'native-start-missing-required-grant'
        candidate = json.loads((ROOT / 'conformance/hub2' / (name + '.json')).read_text())
        self.assertEqual(candidate['name'], name)
        self.assertEqual(candidate['fixtures'], ['hub2.' + name])
        steps = candidate['steps']
        requests = [step['send'] for step in steps if 'send' in step]
        self.assertEqual(requests[0]['method'], 'hub.start')
        self.assertEqual(requests[0]['correlation_id'], '50'*16)
        # Native execution/count/log checks finish before the required denial.
        denied = next(i for i, step in enumerate(steps)
                      if step.get('send', {}).get('correlation_id') == '40'*16)
        control = json.loads((ROOT / 'conformance/hub2/native-start-missing-capability.json').read_text())
        control_steps = control['steps']
        control_at = next(i for i, step in enumerate(control_steps)
                          if step.get('send', {}).get('correlation_id') == '50'*16)
        self.assertEqual(steps[:denied], control_steps[control_at:])
        errors = [step['match'] for step in steps[denied:] if 'error.code' in step.get('match', {})]
        self.assertEqual([row['error.code'] for row in errors],
                         ['permission_denied', 'not_found', 'not_found', 'permission_denied'])
        for row in errors:
            if row['error.code'] == 'permission_denied':
                self.assertFalse(row['error.retryable'])
        starts = [r for r in requests if r['correlation_id'] == '40'*16]
        self.assertEqual(len(starts), 2)
        self.assertEqual(starts[0], starts[1])
        active, pending = gate.inventory()
        self.assertIn(name, active)
        self.assertNotIn('start-missing-capability', pending)
        registry = tomllib.loads((HERE / 'router2-conformance.toml').read_text())
        implementations = registry['implementations']
        self.assertEqual({row['name'] for row in implementations}, set(gate.BACKENDS))
        self.assertEqual(len(implementations), 2)
        for row in implementations:
            self.assertEqual(row['command'], ['python3', 'crates/coglet-mock/router2_peer.py'])
            self.assertTrue(row['finish_on_eof'])
            self.assertIn('hub2.' + name, row['fixtures'])
            self.assertEqual(row['fixtures']['hub2.' + name]['env']['COGLET_FIXTURE_IMPLEMENTATION'],
                             row['name'].removeprefix('router2-'))

    def test_boundary_inputs_preserve_original_ids_and_full_phase_custody(self):
        import importlib.util
        from unittest.mock import patch
        path = ROOT / 'crates/coglet-runtime/tools/generate_router2_boundary_cases.py'
        spec = importlib.util.spec_from_file_location('boundary_inputs', path)
        assert spec is not None and spec.loader is not None
        model = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(model)
        with tempfile.TemporaryDirectory(prefix='router2-boundary-reproduce-') as directory:
            destination = Path(directory)
            with patch.object(model, 'ROOT', destination):
                model.generate()
            output = destination / 'conformance/hub2/native-inbox-boundary-queued.json'
            self.assertEqual(output.read_bytes(), (ROOT / output.relative_to(destination)).read_bytes())
        want = model.expected(b'\0asm\x01\0\0\0')
        other = model.expected(b'\0asm\x01\0\0\0changed')
        self.assertNotEqual(want['code_revision'], other['code_revision'])
        self.assertNotEqual(want['snapshot_hash'], other['snapshot_hash'])
        inbox_id = want['requests']['inbox']['correlation_id']
        cancel_id = want['requests']['cancel']['correlation_id']
        hold_id = want['requests']['hold']['correlation_id']
        self.assertEqual(hold_id, '15'*16)
        self.assertGreater(want['requests']['hold']['timeout_ms'] * 1000, want['manifest']['budgets']['wall_time_us'])
        held, queued, cancelled, final = [want['receiver'][phase] for phase in ('held', 'queued', 'cancelled', 'final')]
        self.assertEqual(held['pending'], [hold_id])
        self.assertEqual(queued['pending'], [hold_id, inbox_id])
        self.assertEqual(cancelled['pending'], [hold_id])
        self.assertEqual(final['pending'], [])
        self.assertEqual(cancelled['cancellations'][cancel_id]['request'], want['requests']['cancel'])
        self.assertEqual(final['operations'][inbox_id]['receipt'], cancelled['cancellations'][cancel_id]['receipt'])
        self.assertEqual(final['operations'][inbox_id]['receipt']['state'], 'cancelled')
        self.assertEqual(queued['operations'][inbox_id]['receipt']['state'], 'queued')
        self.assertNotIn(inbox_id, held['operations'])
        self.assertNotIn('/data/inbox.jsonl', want['files'])
        self.assertEqual(final['operations'][hold_id]['receipt']['state'], 'failed')
        self.assertEqual([a['outcome'] for a in final['audit']], ['queued', 'applied', 'queued', 'applied', 'queued', 'queued', 'cancelled', 'failed'])

    def test_sender_complete_matrix_preserves_original_context_and_obligation(self):
        active, pending = gate.inventory()
        names = {n for n in active if n.startswith("sender-")}
        self.assertEqual(names, {"sender-write-receipt-retry", "sender-inbox-receipt-retry",
            "sender-ticketed-write-receipt", "sender-ticketed-inbox-receipt",
            "sender-native-pause-step-receipt", "sender-native-inbox-cancel", "sender-native-observe-read-tail",
            "sender-action-semantic-relay", "sender-action-ticketed-semantic-relay",
            "sender-lifecycle-deploy-stop-status"})
        self.assertNotIn("all-method-positive-relay-and-exact-grants", pending)
        coverage = json.loads((HERE / "router2-coverage.json").read_text())
        self.assertEqual(set(coverage["additional_implemented"][
            "all-method-positive-relay-and-exact-grants"]), names)
        self.assertTrue(names.isdisjoint(coverage["supplemental_cases"]))
        expected = json.loads((ROOT / "crates/coglet-runtime/examples/support/router2-manage-expected.json").read_text())
        for name in names:
            body = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
            requests = [s['send'] for s in body['steps'] if 'send' in s]
            self.assertFalse(any(r.get('method', '').startswith(('debug.', 'hub.git.')) for r in requests))
            if name in expected['cases']:
                mutation = next(r for r in requests if r['method'] in ('manage.write', 'hub.inbox'))
                poll = next(r for r in requests if r['method'] == 'hub.receipt')
                c = {k: mutation['params'][k] for k in ('actor', 'ticket') if k in mutation['params']}
                self.assertEqual(c, poll['context'])
                self.assertEqual(poll['params']['operation_id'], mutation['correlation_id'])
                self.assertEqual(sum(r == mutation for r in requests), 2)
                want = expected['cases'][name]
                self.assertEqual(list(want['receiver']['operations']), [mutation['correlation_id']])
                saved = want['receiver']['operations'][mutation['correlation_id']]
                self.assertEqual(saved['request'], mutation)
                self.assertEqual(saved['scope'], dict(c, method=mutation['method']))
                self.assertEqual([a['outcome'] for a in want['audit']], ['queued', 'applied'])
                self.assertEqual('ticket' in c, name.startswith('sender-ticketed-'))
                if 'ticket' in c:
                    self.assertTrue(c['actor'].startswith('hub:'))
            if name == 'sender-native-observe-read-tail':
                local = [r for r in requests if r.get('version') == 'local-2']
                self.assertEqual([r['op'] for r in local], ['manage.read', 'manage.tail_log', 'manage.read'])
                self.assertNotIn('context', local[0])  # policy asserts configured actor, not client JSON
                matches = [s['match'] for s in body['steps'] if 'match' in s]
                self.assertTrue(any(m.get('version') == 'local-2' and m.get('error.code') == 'permission_denied' for m in matches))

    def test_positive_action_neutral_original_identity_and_semantic_effect(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location('positive_action_inputs', ROOT / 'crates/coglet-runtime/tools/generate_router2_positive_action.py')
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        body = json.loads((ROOT / f'conformance/hub2/{module.CASE}.json').read_text())
        self.assertEqual(body, module.fixture())
        sends = [step['send'] for step in body['steps'] if 'send' in step]
        self.assertEqual(len(sends), 2)
        self.assertEqual(sends[0], sends[1])
        request = sends[0]
        action = request['params']['action']
        self.assertEqual(request['correlation_id'], action['id'])
        self.assertEqual(request['target'], action['coglet'])
        self.assertNotIn('ticket', request['context'])
        ticketed = module.fixture(module.CASES[1])
        self.assertEqual(ticketed, json.loads((ROOT / f'conformance/hub2/{module.CASES[1]}.json').read_text()))
        ticketed_request = ticketed['steps'][0]['send']
        self.assertEqual(ticketed_request['context'], dict(request['context'], ticket='77' * 16))
        ticketed_request['context'].pop('ticket')
        self.assertEqual(ticketed_request, request)
        self.assertEqual(action['capability'], 'expression.set_expression')
        self.assertEqual(action['args'], dict(expression='happy', intensity=500, duration_ms=60000))
        self.assertEqual(body['steps'][1]['match']['result.accepted'], True)

    def test_queued_revocation_inputs_are_independent_and_closed(self):
        import importlib.util
        path = ROOT / 'crates/coglet-runtime/tools/generate_router2_atomicity_cases.py'
        spec = importlib.util.spec_from_file_location('atomicity_inputs', path)
        inputs = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(inputs)
        wasm = b'data-only generator control, not native proof'
        coverage = json.loads((HERE / "router2-coverage.json").read_text())
        self.assertEqual(coverage["additional_implemented"]["queued-revocation-and-crash-atomicity"], list(inputs.CASES))
        self.assertNotIn("queued-revocation-and-crash-atomicity", coverage["additional_pending"])
        ticket_end = inputs.expected(wasm, 'queued-revocation-ticket-end')
        ticketed, plain = (inputs.cid(inputs.W_TICKETED), inputs.cid(inputs.W_PLAIN))
        final = ticket_end['phases']['final']
        # The exact ended ticket is cancelled (never failed/applied); the other scope applies once.
        self.assertEqual(final['receiver']['operations'][ticketed]['receipt']['state'], 'cancelled')
        self.assertEqual(final['receiver']['operations'][ticketed]['scope']['ticket'], inputs.TICKET)
        self.assertEqual(final['receiver']['operations'][plain]['receipt']['state'], 'applied')
        self.assertEqual([c['path'] for c in final['staged']['changes']], [inputs.PATH_PLAIN])
        self.assertEqual(ticket_end['never_applied'], [inputs.PATH_TICKETED])
        revoked = inputs.expected(wasm, 'queued-revocation-grant-revoked')['phases']['final']
        receipt = revoked['receiver']['operations'][ticketed]['receipt']
        self.assertEqual((receipt['state'], receipt['error']['code']), ('failed', 'permission_denied'))
        self.assertIsNone(revoked['staged'])
        crash = inputs.expected(wasm, 'queued-revocation-crash-atomicity')
        self.assertEqual(crash['final_phase'], 'recovered')
        self.assertEqual(crash['phases']['recovered']['receiver'], crash['phases']['queued']['receiver'])
        self.assertTrue(crash['phases']['recovered']['fenced'])
        # Every committed state is checked from independent inputs; fixtures hold wire frames only.
        for name in inputs.CASES:
            body = json.loads((ROOT / f'conformance/hub2/{name}.json').read_text())
            self.assertEqual(body['fixtures'], ['hub2.' + name])
            sends = [s['send'] for s in body['steps'] if 'send' in s]
            self.assertTrue(all(r['method'] in ('manage.write', 'hub.receipt') for r in sends))
            self.assertEqual(body['peer_role'], 'hub')
        crash_text = json.loads((ROOT / 'conformance/hub2/queued-revocation-crash-atomicity.json').read_text())['description']
        self.assertNotIn('publishes', crash_text)
        self.assertIn('not exercised', crash_text)
        for name in inputs.CASES:
            self.assertEqual(json.loads((ROOT / f'conformance/hub2/{name}.json').read_text())['description'], inputs.DESCRIPTIONS[name])

    def test_saturated_stream_inputs_are_independent_and_closed(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location('saturation_inputs', HERE / 'generate_router2_saturation_cases.py')
        inputs = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(inputs)
        coverage = json.loads((HERE / "router2-coverage.json").read_text())
        self.assertEqual(coverage["additional_implemented"]["saturated-stream-control-fairness"], list(inputs.CASES))
        self.assertNotIn("saturated-stream-control-fairness", coverage["additional_pending"])
        control = ("hub.stop", "hub.cancel", "hub.health", "hub.receipt")
        for name in inputs.CASES:
            body = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
            self.assertEqual(body, inputs.fixture(name))  # generated, never hand edited
            self.assertEqual(body["fixtures"], ["hub2." + name])
            self.assertEqual(body["peer_role"], "hub")
            want = inputs.expected(name)
            steps, release = inputs.build(name)
            kinds = want["kinds"]
            self.assertEqual(len(want["held"]), kinds.count("held"))
            # Bulk is capped at 15 and the sixteenth slot is never bulk.
            held_bulk = [f for f, k in steps if k == "held" and f["method"] not in control]
            self.assertLessEqual(len(held_bulk), 15)
            self.assertEqual(len(held_bulk) + sum(1 for f, k in steps if k == "held" and f["method"] in control), 15)
            for frame, kind in steps:
                if kind == "refused":
                    self.assertNotIn(frame["method"], control)
                if kind == "control":
                    self.assertIn(frame["method"], control)
            # Every refusal is later admitted with the byte-identical frame (ID not consumed).
            refused = [f for f, k in steps if k == "refused"]
            admitted = [f for f, k in steps if k == "admitted"]
            self.assertEqual(admitted, refused[-1:])
            self.assertTrue(all(f == refused[0] for f in refused))
            for r in want["replies"]:
                if r["type"] == "error":
                    self.assertEqual(r["error"], dict(code="resource_exhausted", message="resource_exhausted", retryable=True))
            self.assertEqual(len(want["handler_order"]), len(steps) - len(refused))
            self.assertTrue(release)
            self.assertEqual(body["steps"][-2]["send"], admitted[0])
            self.assertTrue(set(want["release"][str(i)][0] for i in release) <= set(want["held"]))

    def test_port_preserves_frozen_protocol_projections(self):
        # Pins of the original corpus after only the explicit 2.0 version,
        # canonical runtime-wake and hub2 fixture-label projections. These keep
        # the migration guard independent after retiring the duplicate corpus.
        import hashlib
        pins = {
            "enroll-expired": "f4df043b18d996679c8f1a92bdfd8d9eb35ed350ee734533ef7a139f34019cce",
            "enroll-one-use": "a53e4371e93bb203d604256be43b87ee58329d8e4235e847f3e7ae1e07af1835",
            "enroll-reconnect": "903a4e147294ac123e9e1de92222fe47d4523d4ba342da4e899e2b1739cde13c",
            "enroll-unsupported-version": "d7760085e79110241d5305707e5871613eaa309f66c7048263b287cccb605e51",
            "enroll-window-closed": "b62612c39ab6ab609c8f4ca3842961be953521dd06bc61de5840473f449dd0e5",
            "enroll-wrong-node": "cc03aacdba099e21693c0c1b42fe17f2d56a42eeff3a5b758c39f8d449b5ef3c",
            "event-batch-dedup": "b0590863ca444b36794c79c80847c59b74c3ab8055252ae63559d88a2eb02df9",
            "event-coglet-forged-event": "f56616abe105c388841791ffc4309f4915dd4377467ea5f29bd7e0255affbc34",
            "event-empty-probe": "ba0998d6a0ba74fa083c37ac0c670afc0e18d1fe0801eead79b6052b0c245d06",
            "event-foreign-coglet": "70e0fb96ad0f169fc1d7327410438469920025f20584bb1ce5f958e02bb2ca03",
            "event-gap": "d3d330069b2aae34467a5a7ba74390f766f9869fd1aa46efbe701e8bbcf1ebe6",
            "event-offset-conflict": "892d327813379d51c76e2a8f226e13db97980a94b7ad41bd9a928818919dbc97",
            "event-retry-a-after-b": "2c79ad9d9d051381bdbefe406a3b9845b99767c4c962b87e93082ab429a8a725",
            "event-runtime-wake": "ac8155a1ca44d3bbf1948786c229dad96c238050d10c9a55723fca9ffecb8d3a",
            "event-source-gap": "eb3dd12044718dd9c95eb0e2b390922c9f2f5807875d3cb6a3fa5d778310eb0c",
            "event-source-repeat": "40314af9d1a43fc689c6f32496aef5c53867a9888aebcef17491100af204565e",
            "health-minimal": "0b580efde9217c262db6c361a1abe24b1e173f452c040a0628c9eaedd4a27bff",
            "start-before-enroll": "36d7717dd43743eefb5ef6fb138d6387b6ff1aa5c95f0fcc8262ebf6831dafb3"
}
        self.assertEqual(len(pins), 18)
        for name, digest in pins.items():
            ported = json.loads((ROOT / f"conformance/hub2/{name}.json").read_text())
            canonical = json.dumps(ported, sort_keys=True, separators=(",", ":")).encode()
            self.assertEqual(hashlib.sha256(canonical).hexdigest(), digest, name)


if __name__ == "__main__":
    unittest.main()

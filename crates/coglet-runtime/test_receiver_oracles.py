"""Custody/helper regressions, NOT receiver behavioral qualification."""
import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from receiver_oracles import error_only, no_effect, operation
from receiver_peer_driver import identity, stop_owned, teardown


class OracleHelpers(unittest.TestCase):
    def test_current_hash_matches_independent_git_tree(self):
        from receiver_state_hash import snapshot_hash
        for files in ({}, {"/data/dir/a":"ff", "/data/dir.a":"00", "/data/dir0":""},
                      {"/code/a":"61", "/logs/café":"fe00", "/data/z":""}):
            with self.subTest(files=files), tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as tmp:
                env = {**os.environ, "GIT_CONFIG_NOSYSTEM":"1", "GIT_CONFIG_GLOBAL":"/dev/null"}
                subprocess.run(["git", "init", "-q", "--object-format=sha256", tmp], check=True, env=env)
                for path, encoded in files.items():
                    target = Path(tmp) / path[1:]
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes(bytes.fromhex(encoded))
                    target.chmod(0o644)
                subprocess.run(["git", "-C", tmp, "-c", "core.autocrlf=false", "add", "--all"], check=True, env=env)
                actual = subprocess.check_output(["git", "-C", tmp, "write-tree"], text=True, env=env).strip()
                self.assertEqual(snapshot_hash(files), actual)
                self.assertEqual(snapshot_hash(dict(reversed(list(files.items())))), actual)
        for files in ({"/data/a":"", "/data/a/b":""}, {"/code/a/b":"", "/code/a":""},
                      {"/data/.GiT/x":""}, {"/logs/../x":""}):
            with self.subTest(files=files), self.assertRaises(ValueError):
                snapshot_hash(files)

    def test_negative_disclosure_is_closed(self):
        reply = {"type":"error", "correlation_id":"x", "error":{
            "code":"not_found", "message":"not_found", "retryable":False}}
        error_only(reply, "not_found")
        for key in ("result", "size", "update", "sha256"):
            with self.subTest(key=key), self.assertRaises(AssertionError):
                error_only({**reply, key:"private"}, "not_found")

    def test_no_effect_checks_every_nonclock_field_and_journal(self):
        state = {"runtime":{"time":1, "files":{"/data/a":"00"}}, "clock_anchor":{},
                 "staged_boundary":None, "receiver":{"audit":[],"pending":[]}}
        d = {"baseline":state,"state":copy.deepcopy(state),"records":[],"baseline_records":[]}
        d["state"]["runtime"]["time"] = 2
        no_effect(d)
        for mutation in (lambda x: x["state"]["receiver"]["audit"].append({}),
                         lambda x: x["state"]["runtime"]["files"].update({"/data/a":"01"}),
                         lambda x: x["records"].append({})):
            changed = copy.deepcopy(d)
            mutation(changed)
            with self.assertRaises(AssertionError):
                no_effect(changed)

    def test_original_receipt_scope_is_exact_including_ticket(self):
        request = {"method":"debug.write", "correlation_id":"x", "params":{"actor":"hub:a"}}
        canonical = {**request, "method":"manage.write"}
        saved = {"request":canonical,"scope":{"actor":"hub:a","method":"manage.write"},
                 "receipt":{"operation_id":"x"}}
        state = {"receiver":{"operations":{"x":saved}}}
        operation(state, request)
        saved["scope"]["ticket"] = "other"
        with self.assertRaises(AssertionError):
            operation(state, request)


class ProcessCustody(unittest.TestCase):
    def test_only_exact_live_child_can_be_cleaned(self):
        child = subprocess.Popen([sys.executable, "-m", "http.server", "0", "--bind", "127.0.0.1"], stdout=subprocess.DEVNULL,
                                 stderr=subprocess.DEVNULL, start_new_session=True)
        try:
            with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as tmp:
                path = Path(tmp)/"custody.json"
                observed = identity(child.pid)
                assert observed is not None
                start = observed[0]
                path.write_text(json.dumps({"pid":child.pid,"start":start+"wrong"}))
                stop_owned(path)
                self.assertIsNone(child.poll())
                path.write_text(json.dumps({"pid":child.pid,"start":start}))
                stop_owned(path)
                self.assertEqual(child.wait(timeout=3), -9)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()

    def test_oracle_failure_is_teardown_failure_and_cleans_child(self):
        child = subprocess.Popen([sys.executable, "-m", "http.server", "0", "--bind", "127.0.0.1"], stdout=subprocess.DEVNULL,
                                 stderr=subprocess.DEVNULL, start_new_session=True)
        try:
            with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as tmp:
                root = Path(tmp)
                observed = identity(child.pid)
                assert observed is not None
                (root/"action-expired.custody.json").write_text(json.dumps({
                    "pid":child.pid,"start":observed[0]}))
                (root/"action-expired.result.json").write_text(json.dumps({"ok":False,"error":"test control"}))
                with patch.dict(os.environ, {"COGLET_FIXTURE_RECEIVER_STATE":tmp,
                                             "COGLET_CONFORMANCE_CASE":"action-expired"}):
                    with self.assertRaisesRegex(RuntimeError, "actual receiver oracle failed"):
                        teardown()
                self.assertEqual(child.wait(timeout=3), -9)
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()


if __name__ == "__main__":
    unittest.main()

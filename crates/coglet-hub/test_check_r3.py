#!/usr/bin/env python3
"""Parser controls only; synthetic records NEVER count as native execution."""
import contextlib
import fnmatch
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest
from unittest import mock

spec=importlib.util.spec_from_file_location("r3_check",Path(__file__).with_name("check_r3.py"))
assert spec is not None and spec.loader is not None
check=importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

def synthetic_m3_extras(root):
    """Shape-only parser controls: deliberately NOT native qualification proof."""
    def put(name, v):
        p = root / name; p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(v if isinstance(v, bytes) else json.dumps(v).encode())
    scope = dict(coglet="coglet:synthetic", repo="repo:synthetic", base="a"*64, candidate="b"*64,
                 policy_revision="c"*32, wasm_sha256="d"*64, manifest_sha256="e"*64, r3_evidence_sha256="f"*64)
    report: dict = {k: scope[k] for k in ("base", "candidate", "policy_revision")}
    report.update(kind="journal_replay", suite="native-replay-v1", status="passed", checked_at_ms=1, evidence_ref="optimizer-native:"+"1"*64)
    ev = dict(scope=scope, report=report, private_state_review=dict(scope=scope, decision="PreserveSurvivingStateWithoutUndo", evidence_ref="review:synthetic"),
              scorecard=dict(failures=[], episodes=[dict(steps=1, compute=[1], prediction={"Passed": {}}, statements={}, failures=[])]))
    raw = check.wire.encode(ev)
    audit = [json.dumps(dict(synthetic=True))]
    corpus = dict(records=[dict(status="committed", engine=check.APPROVED_ENGINE, record_hash="a"*64, input_hash="b"*64, output_hash="b"*64, calls=[])])
    snap = dict(audit=[[1]], policy_current=[[1]], policy_revisions=[[1]], promotion_proposals=[], promotion_receipts=[], promotion_signing_reservations=[])
    signed = dict(base=scope["base"], revision=scope["candidate"], generation=2,
                  files=[dict(path="bin/step.wasm", bytes="0061736d")], signature="01"*64)
    patch = check.wire.encode(signed).hex()
    text = lambda v: {"text": v.encode().hex()}
    proposal: dict = {k: scope[k] for k in ("coglet", "base", "candidate", "policy_revision")}
    proposal.update(op="propose", correlation_id="synthetic", expected_generation=1, gates=[report])
    for mode in check.M3_POLICY_MODES | {10, 11}:
        record = {**ev, "private_state_review": None} if mode == 17 else ev
        put(f"controls/mode-{mode}/evaluation.cbor", check.wire.encode(record))
        put(f"controls/mode-{mode}/evaluated.json", dict(evaluation=record, observation=dict(control_mode=mode, corpus=corpus), audit=audit, limitation="synthetic parser only"))
    for mode in (10, 11):
        prefix = f"audit/mode-{mode}"
        for stage in ("abort", "ignore"): put(f"{prefix}/{stage}.json", snap)
        put(f"{prefix}/proposal.json", proposal)
        put(f"{prefix}/factory.json", dict(statement=dict(scope=scope, ticket=dict(evidence_ref="factory:synthetic"), proposal_sha256="2"*64, epoch=1, status="done", required=[{}], human_approval=False), signature="01"*64))
        admitted = {**snap, "promotion_proposals": [[text("synthetic"), text("proposed")]]}
        put(f"{prefix}/receipts.json", dict(snapshot=admitted, proposal=proposal, accepted=dict(ok=True), rejected=dict(expected_generation=2),
            admission_audit=dict(phase="admitted", correlation_id="synthetic", evidence_refs=[report["evidence_ref"], "factory:synthetic"])))
        if mode == 10:
            put(f"{prefix}/evaluation.cbor", raw)
            put(f"{prefix}/applied.json", dict(evaluation=ev, observation=dict(applied=dict(commit=scope["candidate"]), signed=signed, receipt=dict(result=dict(state="applied")), reproduction=dict(native_evaluation=report["evidence_ref"]), patch=patch)))
        else:
            winner = dict(coglet=scope["coglet"], revision="3"*32); raw_winner = check.wire.encode(winner)
            after = {**admitted, "audit": [[1], [2]], "policy_current": [[text(scope["coglet"]), text(winner["revision"])]],
                     "policy_revisions": snap["policy_revisions"] + [[text(scope["coglet"]), text(winner["revision"]), {"blob_sha256": hashlib.sha256(raw_winner).hexdigest(), "bytes": len(raw_winner)}, text(scope["policy_revision"])]],
                     "promotion_proposals": [[text("synthetic"), text("invalidated")]]}
            put(f"{prefix}/cas.json", dict(before=admitted, after=after, winner=winner))
    for mode in range(12, 20):
        v = dict(original_native_report=report, reply=dict(ok=False, error=dict(code="permission_denied")), proposal=proposal, audit=dict(phase="rejected", before_commit=scope["base"], after_commit=scope["base"]))
        if mode in (12, 13, 14):
            changed = json.loads(json.dumps(proposal))
            if mode == 12: changed["policy_revision"] = "d"*32
            if mode == 13: changed["gates"][0]["evidence_ref"] = "forged:native-report"
            if mode == 14: changed["gates"][0]["checked_at_ms"] = 1001
            v["proposal"] = changed
        if mode == 16: v = dict(original_native_report=report, reply=v["reply"], allocator_watermark="18446744073709551615")
        if mode == 18: v = dict(report=report, receiver_refusal='Err("synthetic")')
        if mode == 19: v = dict(version="0.1", coglet=scope["coglet"], revision=scope["policy_revision"], status="FROZEN", control_role="factory", human_approval=False, gates=[{}], probation=dict(window_ms=1000))
        put(f"policy/mode-{mode}.json", v)
    for mode in range(20, 25):
        prefix = f"rollback-{mode}"
        for side in ("A", "B"): put(f"{prefix}/native-{side}.json", dict(evaluation=ev, raw=raw.hex(), patch="01" if side == "A" else None, corpus=corpus))
        water = dict(zip(("attempted", "committed", "failed", "budget_exceeded"), map(str, (4,1,3,0) if mode == 22 else (1,1,0,0) if mode == 21 else (0,0,0,0))))
        reducer = dict(decision="Stable" if mode == 21 else "Rollback", started_at="0", last_now="1000" if mode in (21,24) else "100", expires_at="1000",
            step_failures="3" if mode == 22 else "0", consecutive_failures="2" if mode == 23 else "1" if mode == 24 else "0", budget_violations="0", last_sample=dict(healthy=mode in (21,22)), limits=dict(health_interval_ms=10, health_timeout_ms=100, max_step_failures=3, max_consecutive_failures=2, max_budget_violations=1, window_ms=1000))
        state = dict(reducer=reducer, water=water)
        retained = [["audit", audit], ["promotion_probation_history", [json.dumps(dict(operation="synthetic", decision="stable" if mode == 21 else "rollback_required", snapshot=json.dumps(state), health="{}"))]]]
        journals = [dict(status="committed" if i == 0 else "aborted", engine=check.APPROVED_ENGINE, record_hash="a"*64, input_hash="b"*64, output_hash="b"*64, calls=[]) for i in range(4 if mode == 22 else 1)]
        o = dict(decision="RollbackRequired(synthetic)") if mode == 20 else dict(snapshot=state, journals=journals if mode == 22 else None) if mode in (22,23) else state if mode == 24 else dict(commit=scope["candidate"])
        stage = {20:"timeout",21:"stable",22:"counter-equality",23:"counter-equality",24:"unhealthy-at-completion"}[mode]
        put(f"{prefix}/{stage}.json", dict(observation=o, retained=retained, limitation="synthetic parser only"))
        if mode == 21: put(f"{prefix}/healthy-and-stale.json", dict(observation=dict(healthy_applied=o, stale_generation_refused=True, journals=journals), retained=retained, limitation="synthetic parser only"))


def assert_extra_corruptions(test, root, verify):
    """Run against both direct inventory and resealed synthetic publications."""
    cases: list = [(n, None, bad) for n in sorted(check.M3_EXTRA_FILES)
             for bad in ((b"{}", b'{"synthetic":true}') if n.endswith(".json") else (b"garbage", b"\xa0", b"\xf6"))]
    cases += [
        ("controls/mode-2/evaluated.json", "observation.control_mode", 3),
        ("controls/mode-2/evaluated.json", "evaluation.report.evidence_ref", "optimizer-native:"+"9"*64),
        ("controls/mode-2/evaluated.json", "evaluation.scorecard.episodes", []),
        ("policy/mode-12.json", "original_native_report.evidence_ref", "wrong"),
        ("policy/mode-16.json", "allocator_watermark", "0"),
        ("policy/mode-19.json", "control_role", "application"),
        ("audit/mode-10/receipts.json", "admission_audit.evidence_refs", []),
        ("audit/mode-10/applied.json", "observation.reproduction.native_evaluation", "wrong"),
        ("audit/mode-10/applied.json", "observation.patch", "00"),
        ("audit/mode-10/factory.json", "signature", "00"),
        ("audit/mode-11/cas.json", "after.audit", []),
        ("audit/mode-11/cas.json", "after.policy_current", [[1]]),
        ("audit/mode-11/cas.json", "after.policy_revisions", [[1]]),
        ("audit/mode-11/cas.json", "after.promotion_proposals", [[{"text": "73796e746865746963"}, {"text": "70726f706f736564"}]]),
        ("rollback-22/counter-equality.json", "observation.snapshot.water.failed", "2"),
        ("rollback-22/counter-equality.json", "observation.journals", []),
        ("rollback-23/counter-equality.json", "observation.snapshot.reducer.decision", "Stable"),
        ("rollback-24/unhealthy-at-completion.json", "observation.reducer.last_sample.healthy", True)]
    for name, field, bad in cases:
        with test.subTest(artifact=name, field=field, bad=bad):
            p = root / name; original = p.read_bytes()
            if field:
                doc = json.loads(original); target = doc; *keys, key = field.split(".")
                for k in keys: target = target[k]
                target[key] = bad; bad = json.dumps(doc).encode()
            p.write_bytes(bad)
            try:
                with test.assertRaises((AssertionError, KeyError, ValueError, TypeError)): verify()
            finally: p.write_bytes(original)
    p = root / "controls/mode-2/evaluation.cbor"; original = p.read_bytes()
    for field, bad in (("scorecard", {}), ("report", {}), ("scope", {}), ("private_state_review", None)):
        with test.subTest(coherent_cbor_corruption=field):
            docpath = p.with_name("evaluated.json"); old = docpath.read_bytes()
            doc = json.loads(old); doc["evaluation"][field] = bad
            p.write_bytes(check.wire.encode(doc["evaluation"])); docpath.write_text(json.dumps(doc))
            try:
                with test.assertRaises((AssertionError, KeyError, ValueError, TypeError)): verify()
            finally: p.write_bytes(original); docpath.write_bytes(old)
    verify()


class PairTests(unittest.TestCase):
    def pair(self, root):
        for arch in ("x86_64","aarch64"):
            p=root/arch
            p.mkdir()
            runtime={"arch":arch,"mode":"native","cases":3,"wasm_sha256":"a"*64,"setup_sha256":"b"*64,"publication_sha256":"c"*64,"initial_hash":"d"*64,"state_hashes":["1"*64,"2"*64,"2"*64],"replay_hashes":["1"*64,"2"*64,"2"*64],"statuses":["committed","committed","aborted"]}
            (p/"runtime.json").write_text(json.dumps(runtime))
            records=[{"status":s,"output_hash":h,"engine":check.APPROVED_ENGINE,"calls":[{"op":"log","result":0,"argument":{"message":f"parser-control-{n}"}}],"seed":n,"logical_time":10+n,"events":[],"input_hash":"d"*64,"code_hash":"a"*64,"manifest_hash":"b"*64} for n,(s,h) in enumerate(zip(runtime["statuses"],runtime["state_hashes"]))]
            records[2]["failure"]={"kind":"trap"}
            (p/"records.json").write_text(json.dumps(records))
            for name in ("r3_runtime","r3_runtime.build.jsonl","rustc.txt","Cargo.lock"):
                (p/name).write_text("synthetic parser control only")
            (p/"runtime.log").write_text("running 1 test\ntest published_r3_runtime_journal_fs_trap_payload_chain ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n")
            self.seal(p,arch)
    def seal(self,p,arch):
        files={f.name:hashlib.sha256(f.read_bytes()).hexdigest() for f in p.iterdir() if f.name!="manifest.json"}
        (p/"manifest.json").write_text(json.dumps({"head":"a"*40,"run_id":"123","run_attempt":"1","arch":arch,"mode":"native","files":files}))
    def verify(self,root):
        return check.verify_runtime_pair(root,"a"*40,"123","1")
    def test_accepts_complete_identical_executed_inventory(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d);self.pair(p);self.verify(p)
    def test_rejects_missing_leg(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d);self.pair(p)
            import shutil
            shutil.rmtree(p/"aarch64")
            with self.assertRaises(AssertionError):self.verify(p)
    def test_rejects_mismatched_raw_state_hash(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d);self.pair(p);a=p/"aarch64"
            r=json.loads((a/"runtime.json").read_text());r["state_hashes"][0]="e"*64;r["replay_hashes"]=r["state_hashes"]
            (a/"runtime.json").write_text(json.dumps(r));self.seal(a,"aarch64")
            with self.assertRaises(AssertionError):self.verify(p)
    def test_rejects_wrong_run_head_arch_mode_and_missing_records(self):
        for field,value in [("head","f"*40),("run_id","999"),("run_attempt","2"),("arch","x86_64"),("mode","emulated")]:
            with self.subTest(field=field),tempfile.TemporaryDirectory() as d:
                p=Path(d);self.pair(p);a=p/"aarch64"
                m=json.loads((a/"manifest.json").read_text());m[field]=value;(a/"manifest.json").write_text(json.dumps(m))
                with self.assertRaises(AssertionError):self.verify(p)
        with tempfile.TemporaryDirectory() as d:
            p=Path(d);self.pair(p);(p/"aarch64"/"records.json").unlink()
            with self.assertRaises(AssertionError):self.verify(p)
    def test_rejects_zero_skipped_filtered_or_renamed_test(self):
        for text in ["test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out", "test published_r3_runtime_journal_fs_trap_payload_chain ... ignored", "test different ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"]:
            with self.subTest(text=text),tempfile.TemporaryDirectory() as d:
                p=Path(d);self.pair(p);a=p/"aarch64";(a/"runtime.log").write_text(text);self.seal(a,"aarch64")
                with self.assertRaises(AssertionError):self.verify(p)
    def test_rejects_divergent_raw_calls_and_unqualified_engine(self):
        for field, value in [("calls", [{"op":"log","result":0,"argument":{"message":"changed raw bits"}}]), ("engine", {"build":"unqualified","policy":"unqualified"})]:
            with self.subTest(field=field), tempfile.TemporaryDirectory() as d:
                p=Path(d);self.pair(p);a=p/"aarch64"
                records=json.loads((a/"records.json").read_text())
                records[2][field]=value
                (a/"records.json").write_text(json.dumps(records));self.seal(a,"aarch64")
                with self.assertRaises(AssertionError):self.verify(p)
    def test_publication_requires_every_indexed_evidence_blob(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d);blob=b"public parser-only evidence";pin=hashlib.sha256(blob).hexdigest()
            (p/"evidence").mkdir()
            (p/"publication.json").write_text(json.dumps({"reproduction":{"evidence":{"blobs":{"raw-ci":pin}}}}))
            with self.assertRaises(FileNotFoundError):check.publication_files(p)
            (p/"evidence"/pin).write_bytes(blob)
            with mock.patch.object(check, "m3_files", return_value=set()), \
                    mock.patch.object(check, "factory_installed_files", return_value=set()):
                self.assertIn(f"evidence/{pin}",check.publication_files(p))
            (p/"evidence"/pin).write_bytes(b"changed")
            with self.assertRaises(AssertionError):check.publication_files(p)
    def test_rejects_changed_retained_bytes(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d);self.pair(p);(p/"aarch64"/"runtime.json").write_text("{}")
            with self.assertRaises(AssertionError):self.verify(p)

class DiagnosticWrapperTests(unittest.TestCase):
    def run_wrapper(self,exc,secondary=False):
        with tempfile.TemporaryDirectory() as d:
            out=Path(d)/"r3-runtime-x86_64";out.mkdir()
            seal=mock.Mock()
            patches=[mock.patch.object(check,"run_inventory",side_effect=exc),mock.patch.object(check,"seal",seal)]
            if secondary:patches.append(mock.patch.object(check,"_create_new",side_effect=OSError("disk full")))
            with contextlib.ExitStack() as stack,contextlib.redirect_stderr(io.StringIO()) as err:
                for p in patches:stack.enter_context(p)
                with self.assertRaises(type(exc)) as caught:check.run_and_seal_runtime(out)
            self.assertIs(caught.exception,exc)
            seal.assert_not_called()
            diag=check.diagnostics_dir(out)
            self.assertEqual(diag,Path(d)/"r3-runtime-x86_64-diagnostics")
            self.assertFalse((out/"manifest.json").exists())
            files=sorted(p.name for p in diag.iterdir()) if diag.exists() else []
            return files,err.getvalue(),(json.loads((diag/"runner-exception.json").read_text()) if files else None)
    def test_subprocess_failure_is_diagnosed_and_reraised_unsealed(self):
        exc=subprocess.CalledProcessError(101,["r3_runtime"])
        files,_,doc=self.run_wrapper(exc)
        self.assertEqual(files,["runner-exception.json"]);self.assertEqual(doc["type"],"CalledProcessError")
    def test_validation_assertion_is_diagnosed_and_reraised_unsealed(self):
        files,_,doc=self.run_wrapper(AssertionError("bad report"))
        self.assertEqual(files,["runner-exception.json"]);self.assertEqual(doc["message"],"bad report")
    def test_secondary_write_failure_reraises_original_and_reports_on_stderr(self):
        exc=subprocess.CalledProcessError(101,["r3_runtime"])
        files,err,_=self.run_wrapper(exc,secondary=True)
        self.assertEqual(files,[]);self.assertIn("secondary failure",err);self.assertIn("disk full",err)
    def test_existing_diagnostic_is_never_overwritten(self):
        with tempfile.TemporaryDirectory() as d:
            out=Path(d)/"r3-runtime-x86_64";diag=check.diagnostics_dir(out);diag.mkdir()
            (diag/"runner-exception.json").write_bytes(b"prior")
            check.write_failure_diagnostic(out,RuntimeError("x"))
            self.assertEqual((diag/"runner-exception.json").read_bytes(),b"prior")
            self.assertTrue((diag/"runner-exception-1.json").exists())
    def test_success_path_seals_once(self):
        with tempfile.TemporaryDirectory() as d,mock.patch.object(check,"run_inventory"),mock.patch.object(check,"seal") as seal:
            out=Path(d)/"r3-runtime-x86_64";check.run_and_seal_runtime(out)
            seal.assert_called_once_with(out,check.RUNTIME_FILES);self.assertFalse(check.diagnostics_dir(out).exists())

class WorkflowDiagnosticTests(unittest.TestCase):
    text=(Path(__file__).resolve().parents[2]/".github/workflows/rust.yml").read_text()
    def steps(self):
        return [b for b in re.split(r"\n      - ",self.text) if "r3-diagnostics-" in b]
    def test_diagnostic_uploads_are_separate_always_and_correct(self):
        steps=self.steps();self.assertEqual(len(steps),2)
        want={"x86_64":"r3-runtime-x86_64-diagnostics","aarch64":"r3-runtime-aarch64-diagnostics"}
        for arch,path in want.items():
            [s]=[s for s in steps if f"name: r3-diagnostics-{arch}-attempt-" in s]
            self.assertIn("if: always()",s)
            self.assertIn(f"path: ${{{{ runner.temp }}}}/{path}\n",s+"\n")
            self.assertIn("if-no-files-found: warn",s);self.assertNotIn("if-no-files-found: error",s)
    def test_names_are_excluded_by_existing_aggregator_wildcard(self):
        [pattern]=re.findall(r"pattern: (r3-runtime-\*-.*)",self.text)
        glob=pattern.replace("${{ github.run_attempt }}","2")
        self.assertEqual(glob,"r3-runtime-*-attempt-2")
        for arch in ("x86_64","aarch64"):
            self.assertFalse(fnmatch.fnmatchcase(f"r3-diagnostics-{arch}-attempt-2",glob))
            self.assertTrue(fnmatch.fnmatchcase(f"r3-runtime-{arch}-attempt-2",glob))
            self.assertFalse(fnmatch.fnmatchcase(f"r3-runtime-{arch}-attempt-1",glob))
    def test_publication_failure_log_upload_is_always_and_not_qualification(self):
        [step]=[s for s in re.split(r"\n      - ",self.text) if "name: r3-publication-diagnostics-" in s]
        self.assertIn("if: always()",step)
        self.assertIn("path: ${{ runner.temp }}/r3-publication/build.log\n",step)
        self.assertIn("if-no-files-found: warn",step)
        self.assertNotIn("if-no-files-found: error",step)
        self.assertFalse(fnmatch.fnmatchcase("r3-publication-diagnostics-attempt-2","r3-runtime-*-attempt-2"))
    def test_failed_publication_inventory_retains_exact_log_and_refuses(self):
        # Synthetic runner control, not native execution or authenticated CI evidence.
        with tempfile.TemporaryDirectory() as d:
            p=Path(d);exe=p/"fixture";exe.write_bytes(b"synthetic executable")
            build=subprocess.CompletedProcess([],0,json.dumps({"reason":"compiler-artifact","target":{"name":"promotion"},"executable":str(exe)})+"\n","")
            failed=subprocess.CompletedProcess([],101,"synthetic failed test\n","r3-ci archive-failure artifact_id=2 run_id=7 run_attempt=2 request_attempt=1\n")
            with mock.patch.object(check.subprocess,"run",side_effect=[build,failed]), \
                    mock.patch.object(check.subprocess,"check_output",return_value="".join(f"build::{name}: test\n" for name in sorted(check.BUILD_TESTS))):
                with self.assertRaises(subprocess.CalledProcessError):
                    check.run_inventory("build",p/"build.log",check.BUILD_TESTS)
            self.assertEqual((p/"build.log").read_text(),failed.stdout+failed.stderr)
            self.assertFalse((p/"manifest.json").exists())
    def test_existing_success_uploads_unchanged_and_required(self):
        for name in ("r3-publication-","r3-runtime-x86_64-","r3-runtime-aarch64-"):
            [s]=[s for s in re.split(r"\n      - ",self.text) if f"name: {name}attempt-${{{{" in s and "upload-artifact" in s]
            self.assertNotRegex(s.split("with:", 1)[0], r"(?m)^\s*if:");self.assertIn("if-no-files-found: error",s)
    def test_missing_diagnostics_are_not_success_proof(self):
        # Diagnostics are only ever uploaded (warn); nothing downloads or requires them.
        self.assertEqual(self.text.count("r3-diagnostics-"),2)
        self.assertNotIn("r3-diagnostics-*",self.text)
        self.assertNotIn("download-artifact",self.text.split("r3-diagnostics-")[1].split("\n")[0])
        with tempfile.TemporaryDirectory() as d:
            p=Path(d);PairTests("test_accepts_complete_identical_executed_inventory").pair(p)
            (p/"r3-runtime-x86_64-diagnostics").mkdir()
            with self.assertRaises(AssertionError):check.verify_runtime_pair(p,"a"*40,"123","1")

class OperatorInventoryTests(unittest.TestCase):
    def test_extras_reject_placeholders_and_corrupted_custody(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d); synthetic_m3_extras(root)
            check.validate_m3_extras(root)
            assert_extra_corruptions(self, root, lambda: check.validate_m3_extras(root))

    def test_m3_inventory_requires_three_executed_gates_and_exact_raw_bytes(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            for name in ("operator_saga", "operator_saga.build.jsonl"):
                (root / name).write_text("synthetic parser control only")
            for control in check.M3_SEAM_TESTS | check.M3_ROLLBACK_TESTS | check.M3_REMAINING_TESTS:
                log = root / f"{control}.log"
                log.write_text(f"test {control} ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out\n")
            for world, gate in check.M3_TESTS.items():
                p = root / world; p.mkdir()
                blob = b"synthetic raw acquisition control only"
                pin = hashlib.sha256(blob).hexdigest()
                (p / pin).write_bytes(blob)
                record = {"acquisition": dict.fromkeys(("request_sha256", "report_sha256", "archive_sha256"), pin)}
                for name in ("factory.json", "proposal.json", "evaluation.cbor"):
                    (p / name).write_text("synthetic parser control only")
                (p / "evaluated.json").write_text(json.dumps({"evaluation": record}))
                for name in (("applied.json", "patch.json") if world == "gridbot" else ("rejected.json",)):
                    (p / name).write_text("synthetic parser control only")
                (root / f"{gate}.log").write_text(f"test {gate} ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out\n")
            # Synthetic parser bytes, never native qualification evidence.
            for mode in range(1, 5):
                p = root / f"rollback-{mode}"; p.mkdir()
                for name in ("stable", "threshold", "final", "native-A", "native-B"):
                    record = {"synthetic": True, "raw": "01", "patch": "01", "corpus": {"synthetic": True},
                              "evaluation": {"report": {"status": "passed"}, "scorecard": {"synthetic": True}},
                              "observation": {"key_invocations": 0 if mode in (2, 3) else 1}}
                    (p / f"{name}.json").write_text(json.dumps(record))
            synthetic_m3_extras(root)
            check.m3_files(root)
            # Every seam and real rollback selector must execute exactly once.
            for control in check.M3_SEAM_TESTS | check.M3_ROLLBACK_TESTS | check.M3_REMAINING_TESTS:
                log = root / f"{control}.log"; original = log.read_text()
                log.unlink()
                with self.assertRaises(FileNotFoundError): check.m3_files(root)
                for bad in ("", original.replace(" ... ok", " ... ignored"), original.replace("1 passed", "0 passed")):
                    log.write_text(bad)
                    with self.assertRaises(AssertionError): check.m3_files(root)
                log.write_text(original)
            gate = check.M3_TESTS["cartpole"]; p = root / "cartpole"
            blob = b"synthetic raw acquisition control only"; pin = hashlib.sha256(blob).hexdigest()
            log = root / f"{gate}.log"; original = log.read_text()
            for bad in ("", original.replace(" ... ok", " ... ignored"), original.replace("1 passed", "0 passed")):
                log.write_text(bad)
                with self.assertRaises(AssertionError): check.m3_files(root)
            log.write_text(original)
            (p / pin).write_bytes(b"changed")
            with self.assertRaises(AssertionError): check.m3_files(root)
            (p / pin).write_bytes(blob); (p / "unexpected").touch()
            with self.assertRaises(AssertionError): check.m3_files(root)

    def test_publication_refuses_failed_native_join_before_sealing(self):
        with tempfile.TemporaryDirectory() as d, \
                mock.patch.dict(os.environ, {"COGLET_R3_PUBLICATION_DIR": str(Path(d)/"out")}), \
                mock.patch.object(check.platform, "system", return_value="Linux"), \
                mock.patch.object(check.platform, "machine", return_value="x86_64"), \
                mock.patch.object(check.subprocess, "run") as run, \
                mock.patch.object(check, "run_inventory"), \
                mock.patch.object(check, "factory_installed_files"), \
                mock.patch.object(check, "seal") as seal:
            run.side_effect = [subprocess.CompletedProcess([], 0), subprocess.CompletedProcess([], 1, "failed join", "")]
            with self.assertRaises(subprocess.CalledProcessError): check.publication()
            self.assertEqual(run.call_args.args[0], ["bash", "scripts/check_m3_installed.sh"])
            seal.assert_not_called()

    def test_qualification_enables_default_off_native_authority(self):
        import tomllib
        manifest=tomllib.loads(Path(__file__).with_name("Cargo.toml").read_text())
        self.assertEqual(manifest["features"]["default"], [])
        self.assertIn("optimizer-operator", manifest["features"]["r3-qualification"])
        self.assertIn("dep:coglet-gate", manifest["features"]["optimizer-operator"])
        self.assertIs(manifest["dependencies"]["coglet-gate"]["optional"], True)

    def test_publication_requires_installed_proof_before_sealing(self):
        with tempfile.TemporaryDirectory() as d, \
                mock.patch.dict(os.environ, {"COGLET_R3_PUBLICATION_DIR": str(Path(d)/"out")}), \
                mock.patch.object(check.platform, "system", return_value="Linux"), \
                mock.patch.object(check.platform, "machine", return_value="x86_64"), \
                mock.patch.object(check.subprocess, "run"), \
                mock.patch.object(check, "run_inventory") as run, \
                mock.patch.object(check, "seal") as seal, \
                mock.patch.object(check, "publication_files", return_value=set()):
            run.side_effect = [None, RuntimeError("installed proof failed")]
            with self.assertRaisesRegex(RuntimeError, "installed proof failed"):
                check.publication()
            self.assertEqual(run.call_args_list[-1], mock.call(
                "operator_saga", Path(d)/"out/operator-installed.log", check.INSTALLED_TESTS, exact=True,
                env={**os.environ, "COGLET_M3_EVIDENCE_DIR": str(Path(d)/"out/factory-installed")}))
            seal.assert_not_called()

    def test_exact_inventory_refuses_missing_test(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d); exe=p/"fixture"; exe.write_bytes(b"synthetic runner control")
            build=subprocess.CompletedProcess([], 0, json.dumps({"reason":"compiler-artifact", "target":{"name":"promotion"}, "executable":str(exe)})+"\n", "")
            with mock.patch.object(check.subprocess, "run", return_value=build) as run, \
                    mock.patch.object(check.subprocess, "check_output", return_value="other: test\n"):
                with self.assertRaises(AssertionError):
                    check.run_inventory("operator_saga", p/"operator-installed.log", check.INSTALLED_TESTS, exact=True)
                self.assertEqual(run.call_count, 1)
                self.assertIn("r3-qualification", run.call_args.args[0])

    def test_multiple_exact_selectors_are_all_executed_and_counted(self):
        with tempfile.TemporaryDirectory() as d:
            p=Path(d); exe=p/"fixture"; exe.write_bytes(b"synthetic parser-only runner")
            names=sorted("operator_saga::" + n for n in check.INSTALLED_TESTS)
            build=subprocess.CompletedProcess([], 0, json.dumps({"reason":"compiler-artifact", "target":{"name":"promotion"}, "executable":str(exe)})+"\n", "")
            report="".join(f"test {name} ... ok\n" for name in names)
            report+=f"test result: ok. {len(names)} passed; 0 failed; 0 ignored; 0 measured; 1 filtered out\n"
            result=subprocess.CompletedProcess([], 0, report, "")
            listed="".join(f"{name}: test\n" for name in [*names, "unselected"])
            with mock.patch.object(check.subprocess, "run", side_effect=[build,result]) as run, \
                    mock.patch.object(check.subprocess, "check_output", return_value=listed):
                check.run_inventory("operator_saga",p/"operator-installed.log",check.INSTALLED_TESTS,exact=True)
                self.assertEqual(run.call_args.args[0], [str(exe), "--test-threads=1", "--exact", *names])
    def test_installed_inventory_receives_explicit_retained_evidence_directory(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d); exe = p / "fixture"; exe.write_bytes(b"synthetic runner control")
            build = subprocess.CompletedProcess([], 0, json.dumps({"reason": "compiler-artifact", "target": {"name": "promotion"}, "executable": str(exe)}) + "\n", "")
            names = sorted("operator_saga::" + n for n in check.INSTALLED_TESTS)
            report = "".join(f"test {name} ... ok\n" for name in names)
            report += f"test result: ok. {len(names)} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"
            result = subprocess.CompletedProcess([], 0, report, "")
            evidence = p / "factory-installed"
            with mock.patch.object(check.subprocess, "run", side_effect=[build, result]) as run, \
                    mock.patch.object(check.subprocess, "check_output", return_value="".join(f"{name}: test\n" for name in names)):
                check.run_inventory("operator_saga", p / "operator-installed.log", check.INSTALLED_TESTS, exact=True,
                                    env={**os.environ, "COGLET_M3_EVIDENCE_DIR": str(evidence)})
                self.assertEqual(run.call_args.kwargs["env"]["COGLET_M3_EVIDENCE_DIR"], str(evidence))

    def test_factory_installed_inventory_refuses_missing_empty_or_extra_evidence(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d)
            # Five selected tests retain all nine existing negative-control
            # evaluations as well as mode 26 and its real rollback evidence.
            self.assertEqual(len(check.FACTORY_INSTALLED_FILES), 27)
            for mode in range(1, 10):
                self.assertIn(f"controls/mode-{mode}/evaluation.cbor", check.FACTORY_INSTALLED_FILES)
                self.assertIn(f"controls/mode-{mode}/evaluated.json", check.FACTORY_INSTALLED_FILES)
            for name in check.FACTORY_INSTALLED_FILES:
                f = p / name; f.parent.mkdir(parents=True, exist_ok=True); f.write_bytes(b"synthetic inventory only")
            self.assertEqual(check.factory_installed_files(p), check.FACTORY_INSTALLED_FILES)
            for name in check.FACTORY_INSTALLED_FILES:
                f = p / name; raw = f.read_bytes(); f.unlink()
                with self.assertRaises(AssertionError): check.factory_installed_files(p)
                f.write_bytes(b"")
                with self.assertRaises(AssertionError): check.factory_installed_files(p)
                f.write_bytes(raw)
            (p / "unexpected").write_bytes(b"extra")
            with self.assertRaises(AssertionError): check.factory_installed_files(p)

    def test_filtered_counts_remain_exact(self):
        names=sorted("operator_saga::" + n for n in check.INSTALLED_TESTS)
        report="".join(f"test {name} ... ok\n" for name in names)
        report+=f"test result: ok. {len(names)} passed; 0 failed; 0 ignored; 0 measured; 4 filtered out\n"
        check.validate_report(report, check.INSTALLED_TESTS, 4)
        with self.assertRaises(AssertionError):
            check.validate_report(report, check.INSTALLED_TESTS)
        for name in names:
            with self.assertRaises(AssertionError):
                check.validate_report(report.replace(f"test {name} ... ok\n", ""), check.INSTALLED_TESTS, 4)

if __name__=="__main__":unittest.main()

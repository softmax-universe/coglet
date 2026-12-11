"""Portable orchestration tests; not native execution or signed deployment proof."""
import copy
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import provision_compiled_pair as pair


class ProvisionTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def private(self, name, value):
        path = self.root / name
        pair.save(path, value)
        return path

    def test_private_json_rejects_public_symlink_duplicate_and_large_inputs(self):
        path = self.private("config", {"ok": True})
        self.assertEqual(pair.private_json(path), {"ok": True})
        os.chmod(path, 0o644)
        with self.assertRaises(ValueError):
            pair.private_json(path)
        os.chmod(path, 0o600)
        alias = self.root / "alias"
        alias.symlink_to(path)
        with self.assertRaises(OSError):
            pair.private_json(alias)
        duplicate = self.root / "duplicate"
        pair.create(duplicate, b'{"key":1,"key":2}')
        with self.assertRaises(ValueError):
            pair.private_json(duplicate)
        with self.assertRaises(ValueError):
            pair.private_json(path, 1)

    def test_materialize_never_imports_wal_fixture_setup_or_legacy_provenance(self):
        runtime = self.private("runtime", {"wal": "/not-imported", "setup": {
            "manifest": {"id": "unit-test-name"}, "guest_script": "not-imported",
            "initial_files": {"/code/bin/step.wasm": b"code".hex(),
                              "/code/build/provenance.cbor": b"legacy".hex()}}})
        output = self.root / "code"
        pair.materialize(runtime, output, "unit-test-name")
        self.assertEqual((output / "bin/step.wasm").read_bytes(), b"code")
        self.assertFalse((output / "build/provenance.cbor").exists())
        self.assertEqual(sorted(str(p.relative_to(output)) for p in output.rglob("*") if p.is_file()),
                         ["bin/step.wasm", "manifest.json"])

    def test_materialize_refuses_data_paths_traversal_and_identity_substitution(self):
        for name in ("/data/state", "/code/../state", "/code/.git/config", "/code//state"):
            with self.subTest(name=name):
                runtime = self.private("runtime-" + str(len(list(self.root.iterdir()))), {
                    "setup": {"manifest": {"id": "unit-test-name"}, "initial_files": {name: "00"}}})
                with self.assertRaises(ValueError):
                    pair.materialize(runtime, self.root / (runtime.name + "-out"), "unit-test-name")
        with self.assertRaises(ValueError):
            pair.materialize(runtime, self.root / "wrong", "different-name")

    def test_peer_grants_merge_by_method_and_target_without_dropping_existing(self):
        first = {"method": "hub.start", "target": "unit-test-name", "generation": 1, "expires": 100}
        other = {**first, "method": "hub.install"}
        grants = pair.merge_grants([first], other)
        self.assertEqual(grants, [first, other])
        self.assertEqual(pair.merge_grants(grants, first), grants)
        self.assertEqual(pair.merge_grants([], first), [first])
        with self.assertRaises(ValueError):
            pair.merge_grants(grants, {**first, "generation": 2})
        with self.assertRaises(ValueError):
            pair.merge_exact([{"coglet": "one"}], {"coglet": "one", "changed": True}, "coglet")

    def test_explicit_rotation_merges_only_same_policy_higher_receipt_proof(self):
        proof = {"signer": "retained", "signature": "old", "statement": {
            "hub": "hub", "device": "peer", "coglet": "target", "purpose": "delegation",
            "generation": 1, "expires": 200, "methods": ["hub.status"]}}
        successor = copy.deepcopy(proof)
        successor["statement"].update(generation=2, methods=["hub.status", "hub.receipt"])
        successor["signature"] = "new"
        old = {"coglet": "target", "device": "peer", "events": [], "actions": [],
               "grant_generation": 1, "delegation": proof}
        new = {**old, "delegation": successor}
        self.assertEqual(pair.merge_exact([old], new, "coglet", expected=old), [new])
        with self.assertRaises(ValueError):
            pair.merge_exact([old], new, "coglet")
        for invalid in ({**new, "device": "foreign"}, {**new, "events": ["speech"]},
                        {**new, "grant_generation": 2}):
            with self.assertRaises(ValueError):
                pair.merge_exact([old], invalid, "coglet", expected=old)
        for field, value in (("generation", 1), ("expires", 201),
                             ("methods", ["hub.status", "hub.receipt", "hub.stop"])):
            invalid = copy.deepcopy(new)
            invalid["delegation"]["statement"][field] = value
            with self.assertRaises(ValueError):
                pair.merge_exact([old], invalid, "coglet", expected=old)
        with self.assertRaises(ValueError):
            pair.merge_exact([old, old], new, "coglet", expected=old)
        recipe = {"target": {"coglet": "target", "device": "peer"},
                  "profile": {"source_sha256": "original"},
                  "delegation": {"id": "same", "signed": proof}}
        rotated = {**recipe, "delegation": {"id": "same", "signed": successor}}
        self.assertEqual(pair.merge_exact_recipe([recipe], rotated, expected=recipe), [rotated])
        with self.assertRaises(ValueError):
            pair.merge_exact_recipe([recipe], {**rotated, "profile": {}}, expected=recipe)
        with self.assertRaises(ValueError):
            pair.merge_exact_recipe([recipe], rotated)
        grant = {"method": "hub.status", "target": "target", "generation": 1, "expires": 200}
        higher = {**grant, "generation": 2}
        self.assertEqual(pair.merge_grants([grant], higher, expected=grant), [higher])
        with self.assertRaises(ValueError):
            pair.merge_grants([grant], {**higher, "expires": 201}, expected=grant)

    def test_operation_selection_never_fills_missing_registration_grants(self):
        selected = {"events": [{"kind": "intent.report"}],
                    "actions": [{"capability": "intent.request"}]}
        with self.assertRaises(ValueError):
            pair.selected_operations(selected, pair.WORK_GRANTS)
        selected["actions"].append({"capability": "intent.cancel"})
        self.assertEqual(set(pair.selected_operations(selected, pair.WORK_GRANTS)), pair.WORK_GRANTS)

    def state(self):
        return self.private("deployment", {"coglet_binary": "/operator/coglet",
            "operator_socket": "/operator/socket", "deployments": [
                {"operation_id": "first-retained-id", "device": "unit-test-peer", "target": "face"},
                {"operation_id": "second-retained-id", "device": "unit-test-peer", "target": "browser"}]})

    @staticmethod
    def response(operation_id, state="applied"):
        return {"operation_id": operation_id, "receipt": {"state": state}}

    def test_deploy_queued_receipt_stops_pair_and_retry_keeps_original_ids(self):
        path = self.state()
        commands = []
        def queued(command):
            commands.append(command)
            return 3, self.response("first-retained-id", "queued")
        with patch.object(pair, "invoke", queued):
            self.assertFalse(pair.deploy(path)["installed"])
            self.assertFalse(pair.deploy(path)["installed"])
        self.assertEqual(len(commands), 2)
        self.assertEqual(commands[0], commands[1])
        self.assertIn("first-retained-id", commands[0])
        self.assertEqual(len(list((self.root / "attempts").iterdir())), 2)

    def test_pair_success_requires_both_matching_applied_saga_receipts(self):
        path = self.state()
        responses = [(0, self.response("first-retained-id")),
                     (0, self.response("second-retained-id"))]
        with patch.object(pair, "invoke", side_effect=responses) as call:
            result = pair.deploy(path)
        self.assertTrue(result["signed"])
        self.assertTrue(result["installed"])
        self.assertEqual(call.call_count, 2)
        self.assertEqual(result["native_browser_qualification"], "not performed")

    def test_deploy_refuses_wrong_receipt_or_nonzero_failure_even_if_applied(self):
        path = self.state()
        for code, response in [(0, self.response("wrong-id")),
                               (1, self.response("first-retained-id")),
                               (0, self.response("first-retained-id", "failed"))]:
            with self.subTest(code=code, response=response), patch.object(pair, "invoke", return_value=(code, response)) as call:
                self.assertFalse(pair.deploy(path)["installed"])
                self.assertEqual(call.call_count, 1)
        self.assertEqual(pair.private_json(path)["deployments"][0]["operation_id"], "first-retained-id")

    def test_existing_preparation_is_never_overwritten_or_registered_again(self):
        output = self.root / "output"
        output.mkdir()
        plan = self.private("plan", {"hub_root": "/operator/hub", "hub_binary": "/operator/coglet-hub",
            "coglet_binary": "/operator/coglet", "router_config": "/operator/config",
            "operator_socket": "/operator/socket", "qualification": {}, "output": str(output),
            "face": {}, "browser": {}})
        with patch.object(pair, "invoke") as call, self.assertRaises(ValueError):
            pair.prepare(plan)
        call.assert_not_called()


    def preflight_fixture(self):
        methods = sorted(pair.DEPLOY_METHODS)
        receipt = {"registration": {"coglet": "target", "device": "peer", "grant_generation": 1,
            "delegation": {"statement": {"hub": "hub", "device": "peer", "coglet": "target", "expires": 200,
                                          "methods": methods}}},
            "peer": {"device": "peer", "grants": [{"method": m, "target": "target",
                "generation": 1, "expires": 200} for m in methods]}}
        router = {"operator": {"actor": "hub:hub", "operations": ["deploy"], "grants": [{"peer": "peer",
            "method": m, "target": "target", "max_expires_unix_s": 200} for m in methods]}}
        return receipt, router

    def test_preflight_intersects_signed_methods_peer_grants_and_exact_operator_scope(self):
        receipt, router = self.preflight_fixture()
        pair.preflight_registration(receipt, router, 100)
        for field in ("signed", "grant", "ceiling", "foreign_target", "foreign_peer", "foreign_actor", "expired", "generation"):
            r, c = copy.deepcopy(receipt), copy.deepcopy(router)
            if field == "signed":
                r["registration"]["delegation"]["statement"]["methods"].remove("hub.receipt")
            elif field == "grant":
                r["peer"]["grants"] = [g for g in r["peer"]["grants"] if g["method"] != "hub.receipt"]
            elif field == "ceiling":
                c["operator"]["grants"] = [g for g in c["operator"]["grants"] if g["method"] != "hub.receipt"]
            elif field == "foreign_target":
                c["operator"]["grants"][0]["target"] = None
            elif field == "foreign_peer":
                c["operator"]["grants"][0]["peer"] = "other"
            elif field == "foreign_actor":
                c["operator"]["actor"] = "hub:foreign"
            elif field == "expired":
                r["peer"]["grants"][0]["expires"] = 100
            else:
                r["peer"]["grants"][0]["generation"] = 2
            with self.subTest(field=field), self.assertRaises(ValueError):
                pair.preflight_registration(r, c, 100)

    def test_second_member_preflight_failure_never_registers_first_member(self):
        receipt, router = self.preflight_fixture()
        entry = {"registration": "/operator/member", "runtime": "/operator/runtime",
                 "original_wasm": "/operator/wasm", "source_root": "/operator/source",
                 "profile_id": "profile", "delegation_id": "delegation", "generation": 1}
        plan = self.private("plan", {"hub_root": "/operator/hub", "hub_binary": "/operator/hub-bin",
            "coglet_binary": "/operator/cli", "router_config": str(self.private("router", router)),
            "operator_socket": "/operator/socket", "qualification": {}, "output": str(self.root / "output"),
            "face": entry, "browser": entry})
        bad = copy.deepcopy(receipt)
        bad["registration"]["delegation"]["statement"]["methods"].remove("hub.receipt")
        with patch.object(pair, "invoke", side_effect=[(0, receipt), (0, bad)]) as calls, \
                patch.object(pair.time, "time", return_value=100), self.assertRaises(ValueError):
            pair.prepare(plan)
        self.assertEqual([c.args[0][1] for c in calls.call_args_list],
                         ["preview-coglet-registration", "preview-coglet-registration"])
        self.assertFalse((self.root / "output").exists())

    def test_retained_receiver_preserves_native_gates_and_requires_exact_pins(self):
        receiver = {"device": "peer", "hub": "hub", "identity_stdin": True,
                    "authority_path": "/operator/authority", "validator_path": "/operator/validator",
                    "wal_root": "/operator/wal", "quarantine": "/operator/quarantine",
                    "grants": [{"capability": "operator-selected"}], "require_work": True,
                    "adapters": {"browser": {"kill_switch": True}}, "targets": {"old": {"pin": 1}}}
        receipts = {role: {"registration": {"device": "peer", "delegation": {
            "statement": {"hub": "hub"}}}} for role in ("face", "browser")}
        pins = {"face": {"pin": 2}, "browser": {"pin": 3}}
        path = self.private("receiver", receiver)
        merged = pair.retained_receiver(path, {}, receipts, pins)
        self.assertEqual(merged, {**receiver, "targets": {**receiver["targets"], **pins}})
        self.assertEqual(pair.private_json(path), receiver)
        for changes in ({"device": "other"}, {"hub": "other"}, {"identity_stdin": False},
                        {"identity_path": "/key"}, {"invite": "new-invite"},
                        {"targets": {"face": {"conflict": True}}}):
            with self.subTest(changes=changes):
                invalid = self.private("invalid-" + str(len(list(self.root.iterdir()))),
                                       {**receiver, **changes})
                with self.assertRaises(ValueError):
                    pair.retained_receiver(invalid, {}, receipts, pins)


if __name__ == "__main__":
    unittest.main()

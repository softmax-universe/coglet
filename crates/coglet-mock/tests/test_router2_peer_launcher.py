"""Launcher-only controls: no protocol reply or peer execution is synthesized."""
import os
from pathlib import Path
import runpy
import unittest
from unittest.mock import patch

PEER = Path(__file__).resolve().parents[1] / "router2_peer.py"
ROOT = PEER.parents[2]


class ExecCalled(Exception):
    pass


class Router2PeerLauncherTests(unittest.TestCase):
    def launch(self, case):
        with patch.dict(os.environ, {"COGLET_CONFORMANCE_CASE": case}), patch(
            "os.execv", side_effect=ExecCalled
        ) as execute:
            with self.assertRaises(ExecCalled):
                runpy.run_path(str(PEER), run_name="__main__")
        execute.assert_called_once()
        return execute.call_args.args

    def test_every_runtime_mode_uses_one_binary_and_explicit_subcommand(self):
        cases = {
            "installed-identical-retry": "installed",
            "patch-staging-retry": "patch",
            "tail-identical-jsonl": "tail",
            "manage-read-scoped-allowed": "manage",
            "action-expired-current": "action",
            "sender-action-semantic-relay": "action",
            "sender-action-ticketed-semantic-relay": "action",
            "native-start-missing-capability": "caps",
            "native-start-missing-required-grant": "caps",
            "native-inbox-boundary-queued": "boundary",
            "sender-native-inbox-cancel": "boundary",
            "queued-revocation-crash-atomicity": "atomicity",
            "native-lifecycle-start-stop": "native",
        }
        for case, mode in cases.items():
            with self.subTest(case=case):
                self.assertEqual(
                    self.launch(case),
                    (str(ROOT / "target/debug/examples/router2_peer"), ["router2_peer", mode]),
                )

    def test_mock_subcommands_and_separate_lifecycle(self):
        for case, name in {
            "saturated-bulk-control-fairness": "router2_saturation_peer",
            "refusal-version-reenroll-obsolete": "router2_refusal_peer",
            "unknown-case": "router2_conformance_peer",
        }.items():
            with self.subTest(case=case):
                self.assertEqual(self.launch(case), (str(ROOT / "target/debug/examples/router2_mock_peer"), ["router2_mock_peer", name.removeprefix("router2_").removesuffix("_peer")]))
        self.assertEqual(
            self.launch("sender-lifecycle-deploy-stop-status"),
            ("/usr/bin/env", ["env", "python3", str(PEER.with_name("router2_lifecycle_peer.py"))]),
        )


if __name__ == "__main__":
    unittest.main()

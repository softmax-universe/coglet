"""Keep routine CI fast; allow explicitly requested native Mac qualification."""
import unittest

from test_ci_budget import ROOT, budgeted_jobs, parse_jobs, triggers


class ManualDeepWorkflowTests(unittest.TestCase):
    def test_deep_workflows_preserve_main_mac_and_explicit_requests(self):
        expected = {
            "docs-browser.yml": {"workflow_dispatch"},
            # Required newest-main qualification is separate from fast PR CI.
            "softmax-mac-deep.yml": {"push", "workflow_dispatch", "pull_request"},
            # Daily qualification and stability still reuse the Rust suite.
            "rust-deep.yml": {"workflow_dispatch", "workflow_call"},
        }
        for name, events in expected.items():
            with self.subTest(workflow=name):
                self.assertEqual(set(triggers(name)), events)

    def test_routine_checks_stay_on_small_linux_runners(self):
        jobs = budgeted_jobs()
        self.assertTrue(jobs)
        for workflow, name, job in jobs:
            with self.subTest(workflow=workflow, job=name):
                # Standard hosted Ubuntu provides 2 vCPUs privately, 4 publicly.
                self.assertIn("runs-on: ubuntu-24.04\n", job)
                self.assertIn("check_ci_budget.py --job " + name + " --budget 55", job)
                self.assertRegex(job, r"timeout-minutes: [1-5]\n")


if __name__ == "__main__":
    unittest.main()

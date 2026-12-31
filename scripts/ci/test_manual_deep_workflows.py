"""Keep routine CI fast; allow explicitly requested native Mac qualification."""
import unittest

from test_ci_budget import ROOT, budgeted_jobs, parse_jobs, triggers


class ManualDeepWorkflowTests(unittest.TestCase):
    def test_deep_workflows_preserve_scheduled_mac_and_explicit_requests(self):
        expected = {
            "docs-browser.yml": {"workflow_dispatch"},
            # Required newest-main qualification is separate from fast PR CI.
            "softmax-mac-deep.yml": {"schedule", "workflow_dispatch", "pull_request"},
            # Daily qualification and stability still reuse the Rust suite.
            "rust-deep.yml": {"workflow_dispatch", "workflow_call"},
        }
        for name, events in expected.items():
            with self.subTest(workflow=name):
                self.assertEqual(set(triggers(name)), events)

    def test_mac_labels_are_explicit_read_only_qualification(self):
        name = "softmax-mac-deep.yml"
        self.assertEqual(triggers(name)["pull_request"].strip(), "types: [labeled]")
        workflow = (ROOT / ".github/workflows" / name).read_text()
        self.assertIn("permissions:\n  contents: read\n  actions: read\n", workflow)
        jobs = parse_jobs(name)
        guard = "github.event_name != 'pull_request' || github.event.label.name == 'mac-ci' || github.event.label.name == 'full-ci'"
        self.assertIn("    if: " + guard + "\n", jobs["changes"])
        self.assertIn("    if: always() && (" + guard + ")\n", jobs["softmax-mac-deep-gate"])
        # Both the selector and attestation read the default event checkout,
        # not main or a mutable branch ref. Existing native jobs depend on it.
        for job in ("changes", "softmax-mac-deep-gate"):
            self.assertIn("uses: actions/checkout@v4", jobs[job])
            self.assertNotIn("          ref:", jobs[job])
        for job in ("macos-swift-packages", "macos-runtime-conformance",
                    "macos-app-release", "macos-snapshots"):
            self.assertIn("needs:", jobs[job])
            self.assertIn("needs.changes.outputs.macos == 'true'", jobs[job])
            self.assertIn("!github.event.pull_request.draft", jobs[job])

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

"""Exercise the actual workflow expressions with Actions' truthy &&/|| semantics.

This deliberately supports only the literals/operators used by concurrency, not
arbitrary Actions expressions. Strings here are nonempty, so Python and Actions
agree on truthiness and the operand-returning boolean operators.
"""
import ast
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[2]
MAIN_WORKFLOWS = ("swift.yml", "wamr-platforms.yml",
                  "hub-work-host.yml")
PR_WORKFLOWS = ("rust.yml", "conformance.yml", "softmax-mac.yml", "softmax-mac-deep.yml",
                "rust-deep.yml", "conformance-deep.yml", "go-deep.yml", "docs-browser.yml",
                "hub-work-host.yml")


def expression(source, context):
    source = re.sub(r"github\.[a-zA-Z_.]+", lambda m: repr(context[m[0]]), source)
    source = source.replace("&&", " and ").replace("||", " or ").strip()
    tree = ast.parse(source, mode="eval")
    allowed = (ast.Expression, ast.BoolOp, ast.And, ast.Or, ast.Compare,
               ast.Eq, ast.Constant, ast.Load)
    if any(not isinstance(n, allowed) for n in ast.walk(tree)):
        raise AssertionError(f"Unsupported concurrency expression: {source}")
    return eval(compile(tree, "<concurrency>", "eval"), {"__builtins__": {}})


def concurrency(name, event, sha="a" * 40, ref="refs/heads/main", pr: str | int = "", workflow=None, label=""):
    text = (ROOT / ".github/workflows" / name).read_text()
    block = text.split("\nconcurrency:\n", 1)[1].split("\njobs:", 1)[0]
    context = {"github.workflow": workflow or name, "github.event_name": event,
               "github.ref": ref, "github.event.label.name": label, "github.sha": sha,
               "github.event.pull_request.number": pr}
    match = re.search(r"^  group: (.+)$", block, re.M)
    assert match is not None
    group = match[1]
    group = re.sub(r"\$\{\{(.*?)\}\}", lambda m: str(expression(m[1], context)), group)
    match = re.search(r"cancel-in-progress: \$\{\{(.*?)\}\}", block)
    assert match is not None
    cancel = match[1]
    return group.lower(), bool(expression(cancel, context))


class WorkflowConcurrencyTests(unittest.TestCase):
    def test_main_pushes_share_a_slot_and_long_workflows_finish_active_work(self):
        for name in MAIN_WORKFLOWS:
            with self.subTest(workflow=name):
                first = concurrency(name, "push")
                self.assertEqual(first, concurrency(name, "push", sha="b" * 40))
                self.assertEqual(first[1], name == "swift.yml")
                other = concurrency(name, "push", ref="refs/heads/other")
                self.assertNotEqual(first[0], other[0])
                self.assertFalse(other[1])

    def test_scheduled_mac_runs_share_a_slot_and_finish_active_work(self):
        first = concurrency("softmax-mac-deep.yml", "schedule")
        self.assertEqual(first, concurrency("softmax-mac-deep.yml", "schedule", sha="b" * 40))
        self.assertFalse(first[1])

    def test_pr_updates_cancel_only_the_same_pr(self):
        for name in PR_WORKFLOWS:
            with self.subTest(workflow=name):
                first = concurrency(name, "pull_request", pr=123)
                self.assertEqual(first, concurrency(name, "pull_request", sha="b" * 40, pr=123))
                self.assertTrue(first[1])
                self.assertNotEqual(first[0], concurrency(name, "pull_request", pr=124)[0])

    def test_event_and_workflow_domains_never_collide(self):
        groups = []
        for name in sorted(set(PR_WORKFLOWS + MAIN_WORKFLOWS)):
            # Same SHA intentionally: event scoping must protect queue evidence
            # even when dispatch or push happens to qualify the identical commit.
            for event in ("push", "pull_request", "merge_group", "workflow_dispatch", "schedule"):
                group, cancel = concurrency(name, event, pr=123 if event == "pull_request" else "")
                groups.append(group)
                if event in ("merge_group", "workflow_dispatch", "schedule"):
                    self.assertFalse(cancel)
            mq = concurrency(name, "merge_group")
            self.assertNotEqual(mq[0], concurrency(name, "merge_group", sha="b" * 40)[0])
        self.assertEqual(len(groups), len(set(groups)))

    def test_unrelated_label_cannot_cancel_explicit_qualification(self):
        for name in ("rust-deep.yml", "conformance-deep.yml", "softmax-mac-deep.yml",
                     "go-deep.yml", "docs-browser.yml", "hub-work-host.yml"):
            with self.subTest(workflow=name):
                requested = concurrency(name, "pull_request", pr=7, label="full-ci")
                unrelated = concurrency(name, "pull_request", pr=7, label="docs")
                self.assertNotEqual(requested[0], unrelated[0])

    def test_reusable_stability_is_isolated_from_required_workflows(self):
        for name in ("rust-deep.yml", "conformance-deep.yml"):
            required = concurrency(name, "workflow_dispatch")
            stability = concurrency(name, "workflow_dispatch", workflow="stability")
            self.assertNotEqual(required[0], stability[0])


if __name__ == "__main__":
    unittest.main()

"""Exercise version policy against real Git histories and workflow wiring."""
from pathlib import Path
import subprocess
import tempfile
import unittest

from recall_qualification import RECALL_INPUTS, recall_required


class RecallQualificationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = Path(self.tmp.name)
        self.git('init', '-q')
        self.git('config', 'user.email', 'fixture@example.invalid')
        self.git('config', 'user.name', 'Fixture')
        (self.repo / 'other').write_text('old')
        self.old = self.commit('before recall')
        for name in RECALL_INPUTS:
            p = self.repo / 'coglets/recall' / name
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text('fixture')
        self.introduction = self.commit('introduce recall')

    def git(self, *args):
        return subprocess.check_output(['git', '-C', str(self.repo), *args]).decode().strip()

    def commit(self, message):
        self.git('add', '-A')
        self.git('commit', '-qm', message)
        return self.git('rev-parse', 'HEAD')

    def required(self, sha, event='pull_request'):
        return recall_required(self.repo, sha, event, introduction=self.introduction)

    def test_only_old_pr_with_no_recall_can_defer(self):
        self.assertFalse(self.required(self.old))
        self.assertTrue(self.required(self.introduction))
        for event in ('push', 'merge_group', 'workflow_call', 'workflow_dispatch', 'schedule'):
            with self.subTest(event=event), self.assertRaisesRegex(ValueError, 'regular Git blob'):
                self.required(self.old, event)
            self.assertTrue(self.required(self.introduction, event))

    def test_deletion_and_nonregular_inputs_fail(self):
        for name in RECALL_INPUTS:
            p = self.repo / 'coglets/recall' / name
            p.unlink()
            deleted = self.commit('delete input')
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, 'regular Git blob'):
                self.required(deleted)
            p.symlink_to('missing')
            symlink = self.commit('symlink input')
            with self.assertRaisesRegex(ValueError, 'regular Git blob'):
                self.required(symlink)
            p.unlink()
            p.write_text('fixture')
            self.commit('restore input')

    def test_old_branch_partial_import_is_not_a_waiver(self):
        self.git('checkout', '-q', self.old)
        p = self.repo / 'coglets/recall/Cargo.toml'
        p.parent.mkdir(parents=True)
        p.write_text('partial')
        with self.assertRaisesRegex(ValueError, 'regular Git blob'):
            self.required(self.commit('partial recall'))

    def test_unknown_objects_events_and_mutable_refs_fail(self):
        for sha in ('main', '', '0' * 40):
            with self.subTest(sha=sha), self.assertRaises((ValueError, subprocess.CalledProcessError)):
                self.required(sha)
        with self.assertRaises(ValueError):
            self.required(self.old, 'unknown')
        with self.assertRaises(subprocess.CalledProcessError):
            recall_required(self.repo, self.old, 'pull_request', introduction='0' * 40)

    def test_workflow_publishes_validated_decision_and_keeps_all_commands(self):
        root = Path(__file__).resolve().parents[2]
        workflow = (root / '.github/workflows/rust-deep.yml').read_text()
        self.assertIn('recall_required="$(python3 scripts/ci/recall_qualification.py)"', workflow)
        self.assertIn('echo "recall-required=$recall_required"', workflow)
        self.assertIn('recall-required: ${{ steps.select.outputs.recall-required }}', workflow)
        block = workflow.split('      - name: Executable recall guest,', 1)[1].split('      - name: Hosted memory', 1)[0]
        self.assertIn("if: needs.source.outputs.recall-required == 'true'", block)
        for command in ('cargo fmt', '--test guest --test sdk_compat', '--test compiled -- --nocapture', 'cargo clippy'):
            self.assertIn(command, block)
        self.assertNotIn('continue-on-error', block)


if __name__ == '__main__':
    unittest.main()

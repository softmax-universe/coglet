#!/usr/bin/env python3
"""Shared engine contracts; suite adapters must delegate, not fork mechanics."""
import hashlib
from pathlib import Path
import subprocess
import tempfile
import unittest

import ci_inputs as inputs
import ci_paths
import ci_tree_hash
import softmax_mac_paths
import softmax_mac_tree_hash


class SharedInputsTests(unittest.TestCase):
    def test_relocated_app_peer_tests_retain_mac_selection_and_tree_hashing(self):
        path = "crates/coglet-mock/tests/support/app_surface_peer.rs"
        self.assertTrue(inputs.needs_mac([path]))
        self.assertTrue(inputs.needs_ui_app([path]))
        self.assertTrue(inputs.is_mac_tree_input(path))

    def test_adapters_share_policy_functions(self):
        self.assertIs(ci_paths.is_skip_safe, inputs.is_skip_safe)
        self.assertIs(softmax_mac_paths.is_mac_path, inputs.is_mac_path)
        self.assertIs(softmax_mac_tree_hash.is_tree_input, inputs.is_mac_tree_input)
        self.assertIs(ci_tree_hash.GitHubActionsClient, inputs.GitHubActionsClient)
        self.assertIs(softmax_mac_tree_hash.GitHubActionsClient, inputs.GitHubActionsClient)
        for path in ('scripts/ci/ci_inputs.py', 'scripts/ci/test_ci_inputs.py'):
            for suite in inputs.SUITES:
                self.assertTrue(inputs.needs_suite(suite, [path]), (suite, path))
            self.assertTrue(inputs.needs_mac([path]))
            self.assertTrue(inputs.needs_ui_app([path]))
            self.assertTrue(inputs.is_mac_tree_input(path))

    def test_qualification_inputs_reject_missing_and_nonregular_entries(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            def git(*args):
                return subprocess.check_output(['git', '-C', str(repo), *args])
            git('init', '-q')
            git('config', 'user.email', 'ci@example.invalid')
            git('config', 'user.name', 'CI Fixture')
            for path in inputs.RUST_QUALIFICATION_INPUTS:
                p = repo / path
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text('fixture')
            git('add', '.')
            git('commit', '-qm', 'regular inputs')
            sha = git('rev-parse', 'HEAD').decode().strip()
            inputs.validate_rust_inputs(repo, sha)
            for path in inputs.RUST_QUALIFICATION_INPUTS:
                p = repo / path
                p.unlink()
                for kind in ('missing', 'symlink', 'directory'):
                    if kind == 'symlink':
                        p.symlink_to('other')
                    elif kind == 'directory':
                        p.mkdir()
                        (p / 'child').write_text('fixture')
                    git('add', '-A')
                    tree = git('write-tree').decode().strip()
                    with self.subTest(path=path, kind=kind), self.assertRaisesRegex(ValueError, 'regular Git blob'):
                        inputs.validate_rust_inputs(repo, tree)
                    if kind == 'symlink':
                        p.unlink()
                    elif kind == 'directory':
                        (p / 'child').unlink()
                        p.rmdir()
                p.write_text('fixture')
                git('add', '-A')
            for invalid in ('', 'main', '--all'):
                with self.assertRaises(ValueError):
                    inputs.validate_rust_inputs(repo, invalid)

    def test_digest_preserves_raw_paths_modes_objects_and_domain(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp)
            def git(*args):
                return subprocess.check_output(['git', '-C', str(repo), *args])
            git('init', '-q')
            # Sort order, executable mode, symlink, tabs/newlines and raw bytes.
            for path in ('z', 'a\nwith\ttabs', 'raw-\udcff'):
                (repo / path).write_bytes(b'input')
            (repo / 'z').chmod(0o755)
            (repo / 'link').symlink_to('z')
            git('add', '.')
            tree = git('write-tree').decode().strip()
            entries = git('ls-tree', '-r', '--full-tree', '-z', tree).split(b'\0')
            expected = hashlib.sha256(b'test-domain\0')
            for entry in sorted((e for e in entries if e), key=lambda e: e.split(b'\t', 1)[1]):
                expected.update(entry + b'\0')
            digest = inputs.compute_tree_hash(repo, tree, predicate=lambda p: True, domain=b'test-domain\0')
            self.assertEqual(digest, expected.hexdigest())
            self.assertNotEqual(digest, inputs.compute_tree_hash(repo, tree, predicate=lambda p: True, domain=b'other\0'))
            with self.assertRaises(ValueError):
                inputs.compute_tree_hash(repo, tree, predicate=lambda p: False, domain=b'test')
            with self.assertRaises(ValueError):
                inputs.compute_tree_hash(repo, '--all', predicate=lambda p: True, domain=b'test')
            with self.assertRaises(RuntimeError):
                inputs.compute_tree_hash(repo, 'missing', predicate=lambda p: True, domain=b'test')


if __name__ == '__main__':
    unittest.main()

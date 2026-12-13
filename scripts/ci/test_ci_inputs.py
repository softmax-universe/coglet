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

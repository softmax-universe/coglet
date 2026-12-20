"""Real SQLite/WAL and single-owner lease, also run by the macOS common job."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / 'sdk/surface-python'))
from coglet_surface.ledger import Ledger
from coglet_surface.errors import ProtocolError


class LedgerLeaseTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='softmax-ledger-lease-')
        self.addCleanup(self.tmp.cleanup)
        self.path = Path(self.tmp.name) / 'ledger.sqlite3'

    def test_real_wal_reopen_keeps_same_lease_inode_and_identity(self):
        first = Ledger(self.path, 'lease-identity', True)
        self.addCleanup(first.close)
        self.assertEqual(first.db.execute('PRAGMA journal_mode').fetchone(), ('wal',))
        lease = Path(str(self.path) + '.lock')
        inode = lease.stat().st_ino
        first.close()
        with self.assertRaises(ProtocolError):
            Ledger(self.path, 'foreign-identity', False)
        second = Ledger(self.path, 'lease-identity', False)
        self.addCleanup(second.close)
        self.assertEqual(lease.stat().st_ino, inode)
        self.assertEqual(second.db.execute("SELECT value FROM meta WHERE key='identity'").fetchone(), ('lease-identity',))

    def test_other_process_cannot_open_live_ledger(self):
        first = Ledger(self.path, 'lease-identity', True)
        self.addCleanup(first.close)
        code = '''import sys
from coglet_surface.ledger import Ledger
from coglet_surface.errors import ProtocolError
try:
    Ledger(sys.argv[1], 'lease-identity', False)
except ProtocolError as exc:
    assert str(exc) == 'ledger in use by another surface', str(exc)
else:
    raise AssertionError('concurrent ledger admitted')
'''
        env = dict(os.environ, PYTHONPATH=str(Path(__file__).resolve().parents[4] / 'sdk/surface-python'))
        child = subprocess.run([sys.executable, '-c', code, str(self.path)], env=env,
                               capture_output=True, text=True, timeout=10)
        self.assertEqual(child.returncode, 0, child.stderr)
        self.assertEqual(first.db.execute('PRAGMA integrity_check').fetchone(), ('ok',))

    def test_darwin_branch_uses_sidecar_not_sqlite_inode(self):
        # Portable branch regression, NOT a claim of Darwin kernel qualification.
        # The same tests run unpatched under the native macOS workflow as well.
        with patch('coglet_surface.ledger.sys.platform', 'darwin'):
            first = Ledger(self.path, 'lease-identity', True)
            self.addCleanup(first.close)
            with self.assertRaisesRegex(ProtocolError, 'in use'):
                Ledger(self.path, 'lease-identity', False)
            self.assertEqual(first.db.execute('PRAGMA journal_mode').fetchone(), ('wal',))

    def test_refuses_symlink_and_hardlinked_lease_without_mutating_target(self):
        first = Ledger(self.path, 'lease-identity', True)
        first.close()
        lease = Path(str(self.path) + '.lock')
        lease.unlink()  # no owner is live; simulate hostile pre-existing lease
        target = Path(self.tmp.name) / 'private-target'
        target.write_bytes(b'unchanged')
        target.chmod(0o600)
        lease.symlink_to(target)
        with self.assertRaises(ProtocolError):
            Ledger(self.path, 'lease-identity', False)
        lease.unlink()
        os.link(target, lease)
        with self.assertRaises(ProtocolError):
            Ledger(self.path, 'lease-identity', False)
        self.assertEqual(target.read_bytes(), b'unchanged')

    def test_refuses_hardlinked_database_even_under_another_lease_name(self):
        with patch('coglet_surface.ledger.sys.platform', 'darwin'):
            first = Ledger(self.path, 'lease-identity', True)
            self.addCleanup(first.close)
            alias = Path(self.tmp.name) / 'alias.sqlite3'
            os.link(self.path, alias)
            with self.assertRaisesRegex(ProtocolError, 'unaliased'):
                Ledger(alias, 'lease-identity', False)
            self.assertEqual(first.db.execute('PRAGMA integrity_check').fetchone(), ('ok',))

    def test_refuses_nonprivate_lease(self):
        first = Ledger(self.path, 'lease-identity', True)
        first.close()
        Path(str(self.path) + '.lock').chmod(0o644)
        with self.assertRaises(ProtocolError):
            Ledger(self.path, 'lease-identity', False)

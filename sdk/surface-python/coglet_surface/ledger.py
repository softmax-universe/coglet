"""Single-owner SQLite receipt ledger (local filesystem, not network storage)."""
import fcntl
import os
import sqlite3
import stat
import sys

from .errors import ProtocolError


class Ledger:
    def __init__(self, path, identity, create, *, contract_profile='surface-0.1', catalog=None):
        self.fd = None
        self.lock_fd = None
        self.db = None
        try:
            flags = os.O_RDWR | os.O_NOFOLLOW
            if create:
                flags |= os.O_CREAT | os.O_EXCL
            self.fd = os.open(path, flags, 0o600)
            info = os.fstat(self.fd)
            if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
                    or stat.S_IMODE(info.st_mode) != 0o600 or info.st_nlink != 1):
                raise ProtocolError('ledger must be an owned private unaliased regular file')
            # Darwin's flock and SQLite's database locks conflict, even in one
            # process. Lease a separate private inode; never unlink it on close
            # (unlink would let a successor lease a different inode concurrently).
            self.lock_fd = os.open(os.fspath(path) + '.lock', os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
            lock_info = os.fstat(self.lock_fd)
            if (not stat.S_ISREG(lock_info.st_mode) or lock_info.st_uid != os.getuid()
                    or stat.S_IMODE(lock_info.st_mode) != 0o600 or lock_info.st_nlink != 1):
                raise ProtocolError('ledger lease must be an owned private unaliased regular file')
            try:
                fcntl.flock(self.lock_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                # Retain compatibility with already-running pre-sidecar clients
                # on systems where flock is independent of SQLite's fcntl locks.
                if sys.platform != 'darwin':
                    fcntl.flock(self.fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as exc:
                raise ProtocolError('ledger in use by another surface') from exc
            self.db = sqlite3.connect(path)
            if not create:
                retained = self.db.execute("SELECT value FROM meta WHERE key='identity'").fetchone()
                if not retained or retained[0] != identity:
                    raise ProtocolError('lost ledger or identity mismatch; reconcile and rotate identity')
                required = {'meta', 'actions'}
                tables = {r[0] for r in self.db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
                if not required <= tables:
                    raise ProtocolError('incomplete ledger; reconcile and rotate identity')
            catalog_identity = catalog.ledger_identity() if catalog else {}
            if not create:
                saved = dict(self.db.execute('SELECT key,value FROM meta'))
                retained_catalog = {k: saved[k] for k in ('catalog_pin', 'catalog', 'catalog_set') if k in saved}
                if (saved.get('contract_profile', 'surface-0.1') != contract_profile
                        or retained_catalog != catalog_identity):
                    raise ProtocolError('catalog/profile replay identity mismatch')
            self.db.execute('PRAGMA journal_mode=WAL')
            self.db.execute('PRAGMA synchronous=FULL')
            if create:
                with self.db:
                    self.db.execute('CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT)')
                    self.db.execute('CREATE TABLE actions (coglet TEXT, id TEXT, envelope BLOB, '
                                    'receipt BLOB, outcome BLOB, PRIMARY KEY (coglet,id))')
                    self.db.execute("INSERT INTO meta VALUES ('identity', ?)", (identity,))
                    self.db.execute("INSERT INTO meta VALUES ('contract_profile', ?)", (contract_profile,))
                    if catalog is not None:
                        self.db.executemany('INSERT INTO meta VALUES (?,?)',
                            catalog_identity.items())
            # A separate table: older versions insert into actions with positional VALUES.
            with self.db:
                self.db.execute('CREATE TABLE IF NOT EXISTS retention (coglet TEXT, id TEXT, '
                                'ended INTEGER, PRIMARY KEY (coglet,id))')
                self.db.execute('CREATE INDEX IF NOT EXISTS retention_ended ON retention (ended)')
        except BaseException as exc:
            self.close()
            if isinstance(exc, FileExistsError):
                raise ProtocolError('ledger exists; creation requires a new identity and fresh file') from exc
            if isinstance(exc, (OSError, sqlite3.DatabaseError)):
                raise ProtocolError('lost, unsafe or corrupt ledger; reconcile and rotate identity') from exc
            raise

    def close(self):
        try:
            if self.db is not None:
                self.db.close()
        finally:
            try:
                if self.fd is not None:
                    os.close(self.fd)
                    self.fd = None
            finally:
                if self.lock_fd is not None:
                    os.close(self.lock_fd)
                    self.lock_fd = None

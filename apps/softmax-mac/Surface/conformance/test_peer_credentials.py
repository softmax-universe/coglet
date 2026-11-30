"""Kernel peer admission: portable refusal tests plus real host socket checks."""
import ctypes
import errno
import os
from pathlib import Path
import socket
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / 'sdk/surface-python'))
from coglet_surface import transport


class DarwinCredentialTests(unittest.TestCase):
    def libc(self, *, uid=501, result=0):
        def getpeereid(fd, uid_pointer, gid_pointer):
            self.assertEqual(fd, 27)
            self.assertIsInstance(uid_pointer._obj, ctypes.c_uint32)
            self.assertIsInstance(gid_pointer._obj, ctypes.c_uint32)
            uid_pointer._obj.value = uid
            gid_pointer._obj.value = 20
            return result
        return Mock(getpeereid=Mock(side_effect=getpeereid))

    def accept(self, libc, *, uid=501, pid=None):
        peer = Mock(spec=['fileno', 'close'])  # no Python getpeereid on Darwin
        peer.fileno.return_value = 27
        listener = transport.UnixListener('/unused/socket', runtime_uid=uid, runtime_pid=pid)
        listener.socket = Mock()
        listener.socket.accept.return_value = (peer, '')
        with patch.object(transport.sys, 'platform', 'darwin'), patch.object(ctypes, 'CDLL', return_value=libc) as load:
            try:
                actual = listener.accept()
            except BaseException:
                peer.close.assert_called_once_with()
                raise
            load.assert_called_once_with(None, use_errno=True)
            peer.close.assert_not_called()
            return actual, peer

    def test_libc_uid_authenticated_when_python_socket_has_no_getpeereid(self):
        libc = self.libc()
        actual, peer = self.accept(libc)
        self.assertIs(actual, peer)
        libc.getpeereid.assert_called_once()
        self.assertEqual(libc.getpeereid.restype, ctypes.c_int)
        self.assertEqual(libc.getpeereid.argtypes, [ctypes.c_int, ctypes.POINTER(ctypes.c_uint32), ctypes.POINTER(ctypes.c_uint32)])

    def test_wrong_uid_and_unavailable_required_pid_close_peer(self):
        for kwargs in ({'uid': 502}, {'pid': 27}):
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(PermissionError, 'unauthenticated runtime peer'):
                self.accept(self.libc(), **kwargs)

    def test_syscall_failure_cannot_use_output_uid(self):
        with patch.object(ctypes, 'get_errno', return_value=errno.EBADF):
            with self.assertRaises(OSError) as raised:
                self.accept(self.libc(result=-1))
            self.assertEqual(raised.exception.errno, errno.EBADF)

    def test_missing_native_symbol_closes_peer(self):
        with self.assertRaisesRegex(PermissionError, 'OS peer credentials unavailable'):
            self.accept(Mock(spec=[]))


class HostKernelCredentialTests(unittest.TestCase):
    def test_real_socket_uid_accept_and_wrong_uid_or_pid_refusal(self):
        # This same test executes on Linux and hosted Darwin. No mocked platform
        # or credentials here. Resolving only the newly-owned fixture handles /var.
        with tempfile.TemporaryDirectory(prefix='pc-') as tmp:
            path = Path(tmp).resolve() / 's'
            for uid, pid, allowed in ((os.getuid(), None, True),
                                      (os.getuid() + 1, None, False),
                                      (os.getuid(), os.getpid() + 1, False)):
                with self.subTest(uid=uid, pid=pid):
                    with transport.UnixListener(path, runtime_uid=uid, runtime_pid=pid) as listener:
                        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as client:
                            client.settimeout(2)
                            client.connect(str(path))
                            if allowed:
                                with listener.accept() as peer:
                                    peer.sendall(b'authenticated')
                                    self.assertEqual(client.recv(64), b'authenticated')
                            else:
                                with self.assertRaises(PermissionError):
                                    listener.accept()
                                self.assertEqual(client.recv(64), b'')
                    self.assertFalse(path.exists())


if __name__ == '__main__':
    unittest.main()

import os
import socket
import stat
import tempfile
from pathlib import Path
import pytest


@pytest.fixture
def short_path():
    # Relative bind paths stay below AF_UNIX limits in long worker workspaces.
    with tempfile.TemporaryDirectory(prefix='cg-', dir='.') as directory:
        yield Path(os.path.relpath(directory))

from coglet_surface.codec import encode
from coglet_surface.surface import ProtocolError


def test_framing_handles_fragments_coalescing_and_eof():
    from coglet_surface.transport import Frames, frame
    parser = Frames()
    a, b = b'abc', b'defg'
    wire = frame(a) + frame(b)
    assert parser.feed(wire[:2]) == []
    assert parser.feed(wire[2:6]) == []
    assert parser.feed(wire[6:]) == [a, b]
    parser.eof()
    for n in (0, 1048577):
        with pytest.raises(ProtocolError):
            Frames().feed(n.to_bytes(4, 'big'))
    parser.feed(b'\x00')
    with pytest.raises(ProtocolError):
        parser.eof()


def test_serve_stops_coalesced_dispatch_when_callback_disconnects(tmp_path):
    from coglet_surface.surface import Surface
    from coglet_surface.transport import serve, frame
    from test_surface import SURFACE, COGLET, CID
    surface = Surface(SURFACE, {COGLET}, tmp_path / 'ledger', create=True,
                      clock=lambda: 0, stop=lambda: None)
    client, server = socket.socketpair()
    reply = frame(encode('surface::surface-message', dict(type='hello_reply', body=dict(
        selection={'version': '0.1'}, correlation_id=CID))))
    client.sendall(reply + reply)
    try:
        serve(surface, server.fileno(), server.fileno(), hello_id=CID,
              configured=surface.disconnect)
        assert surface.state == 'closed'
    finally:
        surface.close()
        client.close()
        server.close()


def test_transport_revocation_drops_unsent_private_frames_and_fails_partial():
    from coglet_surface.transport import Output
    from test_surface import CID
    private = encode('surface::surface-message', dict(type='read_reply', body=dict(
        correlation_id=CID, ok=True, value={'secret': 1}, snapshot=1)))
    output = Output()
    output.append(private, 0)
    output.revoke(1)
    assert not output
    output.append(private, 1)
    output.consume(1)
    with pytest.raises(ProtocolError, match='partial'):
        output.revoke(2)


def test_private_socket_permissions_and_peer_credentials(short_path):
    from coglet_surface.transport import UnixListener
    directory = short_path / 'private'
    directory.mkdir(mode=0o700)
    path = directory / 'surface.sock'
    with UnixListener(path, runtime_uid=os.getuid()) as listener:
        assert stat.S_IMODE(path.stat().st_mode) == 0o600
        with socket.socket(socket.AF_UNIX) as client:
            client.connect(str(path))
            with listener.accept() as peer:
                assert peer.family == socket.AF_UNIX
    assert not path.exists()
    directory.chmod(0o755)
    with pytest.raises(PermissionError):
        with UnixListener(path, runtime_uid=os.getuid()):
            pass


@pytest.mark.parametrize('stage', ['chmod', 'listen'])
def test_failed_listener_setup_removes_own_path_and_can_retry(short_path, monkeypatch, stage):
    from coglet_surface import transport
    path = short_path / 's'
    listener = transport.UnixListener(path, runtime_uid=os.getuid())
    error = OSError('injected setup failure')
    sockets = []

    class TrackedSocket(socket.socket):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            sockets.append(self)

        def listen(self, backlog=1):
            if stage == 'listen':
                raise error
            return super().listen(backlog)

    with monkeypatch.context() as patch:
        patch.setattr(transport.socket, 'socket', TrackedSocket)
        if stage == 'chmod':
            def fail_chmod(*args):
                raise error
            patch.setattr(transport.os, 'chmod', fail_chmod)
        with pytest.raises(OSError) as raised:
            listener.__enter__()
    assert raised.value is error
    assert sockets[0].fileno() == -1
    assert listener.socket is None
    assert not path.exists()
    with listener:
        assert path.is_socket()
    assert not path.exists()


@pytest.mark.parametrize('kind', ['file', 'socket'])
def test_listener_refuses_preexisting_entry(short_path, monkeypatch, kind):
    from coglet_surface import transport
    path = short_path / 's'
    with socket.socket(socket.AF_UNIX) as existing:
        if kind == 'socket':
            existing.bind(str(path))
        else:
            path.write_text('keep me')
        before = path.lstat()
        created = []
        real_socket = socket.socket

        def track_socket(*args):
            sock = real_socket(*args)
            created.append(sock)
            return sock

        monkeypatch.setattr(transport.socket, 'socket', track_socket)
        with pytest.raises(OSError):
            transport.UnixListener(path, runtime_uid=os.getuid()).__enter__()
        assert created[0].fileno() == -1
        assert path.lstat() == before
        if kind == 'file':
            assert path.read_text() == 'keep me'


@pytest.mark.parametrize('kind', ['file', 'socket', 'symlink'])
def test_failed_listener_setup_preserves_replacement(short_path, monkeypatch, kind):
    from coglet_surface import transport
    path = short_path / 's'
    saved = short_path / 'original'
    error = OSError('setup failed after replacement')
    with socket.socket(socket.AF_UNIX) as replacement:
        def replace_and_fail(*args):
            path.rename(saved)  # Keep the original inode live (no inode reuse).
            if kind == 'socket':
                replacement.bind(str(path))
            elif kind == 'symlink':
                path.symlink_to(saved)
            else:
                path.write_text('replacement')
            raise error

        monkeypatch.setattr(transport.os, 'chmod', replace_and_fail)
        with pytest.raises(OSError) as raised:
            transport.UnixListener(path, runtime_uid=os.getuid()).__enter__()
        assert raised.value is error
        assert path.lstat().st_ino != saved.lstat().st_ino
        if kind == 'socket':
            assert path.is_socket()
        elif kind == 'symlink':
            assert path.is_symlink()
        else:
            assert path.read_text() == 'replacement'


@pytest.mark.parametrize('cleanup', ['lstat', 'unlink', 'close'])
def test_listener_cleanup_error_preserves_setup_error(short_path, monkeypatch, cleanup):
    from coglet_surface import transport
    path = short_path / 's'
    setup_error = RuntimeError('original setup error')
    cleanup_error = OSError('cleanup failed')
    sockets = []

    class FailingSocket(socket.socket):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, **kwargs)
            sockets.append(self)

        def close(self):
            super().close()
            if cleanup == 'close':
                raise cleanup_error

    def fail_cleanup(*args):
        raise cleanup_error

    def fail_chmod(*args):
        if cleanup in ('lstat', 'unlink'):
            monkeypatch.setattr(Path, cleanup, fail_cleanup)
        raise setup_error

    monkeypatch.setattr(transport.socket, 'socket', FailingSocket)
    monkeypatch.setattr(transport.os, 'chmod', fail_chmod)
    with pytest.raises(RuntimeError) as raised:
        transport.UnixListener(path, runtime_uid=os.getuid()).__enter__()
    assert raised.value is setup_error
    assert sockets[0].fileno() == -1


def test_wrong_socket_peer_uid_is_not_trusted(short_path):
    from coglet_surface.transport import UnixListener
    short_path.chmod(0o700)
    with UnixListener(short_path / 's', runtime_uid=os.getuid() + 1) as listener:
        with socket.socket(socket.AF_UNIX) as client:
            client.connect(str(short_path / 's'))
            with pytest.raises(PermissionError):
                listener.accept()

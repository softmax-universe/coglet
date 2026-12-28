"""Private local stream transport. No TCP or claimed-identity authentication."""
from collections import deque
import os
from pathlib import Path
import select
import socket
import stat
import struct
import sys
import time

from .surface import MAX_FRAME, ProtocolError, private_frame, authority_frame
from .codec import decode_profile


def frame(raw):
    if not 0 < len(raw) <= MAX_FRAME:
        raise ProtocolError('invalid frame length')
    return len(raw).to_bytes(4, 'big') + raw


class Frames:
    def __init__(self):
        self.buffer = bytearray()
        self.size = None

    def feed(self, data):
        result = []
        view = memoryview(data)
        while view:
            needed = (4 if self.size is None else self.size) - len(self.buffer)
            take = min(needed, len(view))
            self.buffer.extend(view[:take])
            view = view[take:]
            if len(self.buffer) < (4 if self.size is None else self.size):
                continue
            if self.size is None:
                self.size = int.from_bytes(self.buffer, 'big')
                self.buffer.clear()
                if not 0 < self.size <= MAX_FRAME:
                    raise ProtocolError('invalid frame length')
            else:
                result.append(bytes(self.buffer))
                self.buffer.clear()
                self.size = None
        return result

    def eof(self):
        if self.buffer or self.size is not None:
            raise ProtocolError('EOF mid-frame')


class Output:
    """Bounded output queue retaining revocation metadata through partial writes."""
    def __init__(self):
        self.frames = deque()
        self.offset = 0

    def __bool__(self):
        return bool(self.frames)

    def append(self, raw, generation):
        if len(self.frames) >= 128:
            raise ProtocolError('resource_exhausted: transport queue overflow')
        item = (frame(raw), generation, private_frame(raw), authority_frame(raw))
        message = decode_profile(raw)
        if message['type'] == 'kill':
            # Never interrupt a partially transmitted frame. Kill/health are
            # notifications; native stop has already happened independently.
            index = 1 if self.offset else 0
            self.frames.insert(index, item)
        elif message['type'] == 'health' and message['body']['state'] == 'stopped':
            index = 1 if self.offset else 0
            if len(self.frames) > index and decode_profile(self.frames[index][0][4:])['type'] == 'kill':
                index += 1
            self.frames.insert(index, item)
        else:
            self.frames.append(item)

    def revoke(self, generation, *, killed=False):
        def revoked(item):
            return (item[2] and item[1] != generation) or (killed and item[3])
        if self.frames and self.offset and revoked(self.frames[0]):
            raise ProtocolError('revoked partial private frame')
        self.frames = deque(item for item in self.frames if not revoked(item))

    def peek(self):
        return memoryview(self.frames[0][0])[self.offset:]

    def consume(self, count):
        self.offset += count
        if self.offset == len(self.frames[0][0]):
            self.frames.popleft()
            self.offset = 0


class UnixListener:
    """Linux SO_PEERCRED / BSD getpeereid plus optional supervisor PID binding.

    Directory must already exist, owned by the surface user, mode exactly 0700.
    Never unlinks a pre-existing path, and rejects symlink directories.
    """
    def __init__(self, path, *, runtime_uid, runtime_pid=None):
        self.path = Path(path)
        self.uid, self.pid = runtime_uid, runtime_pid
        self.socket = None

    def __enter__(self):
        directory = self.path.parent
        info = directory.lstat()
        if (not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid()
                or stat.S_IMODE(info.st_mode) != 0o700 or directory.resolve() != directory.absolute()):
            raise PermissionError('surface socket directory must be private and not symlinked')
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        identity = None
        try:
            sock.bind(str(self.path))
            info = self.path.lstat()
            identity = (info.st_dev, info.st_ino)
            self.inode = info.st_ino
            os.chmod(self.path, 0o600)
            sock.listen(1)
        except BaseException:
            # A failed bind owns nothing. After bind, retire only the entry
            # captured by this attempt, never a replacement at the same path.
            try:
                if identity is not None:
                    info = self.path.lstat()
                    if (info.st_dev, info.st_ino) == identity and stat.S_ISSOCK(info.st_mode):
                        self.path.unlink()
            except BaseException:
                pass  # Best-effort cleanup must not mask the setup exception.
            try:
                sock.close()
            except BaseException:
                pass
            raise
        self.socket = sock
        return self

    def accept(self):
        peer, _ = self.socket.accept()
        return self.authenticate(peer, self.uid, self.pid)

    @staticmethod
    def authenticate(peer, runtime_uid, runtime_pid=None):
        """Check a connected peer's kernel credentials, on either end of the link. Closes a wrong one."""
        try:
            if sys.platform.startswith('linux'):
                pid, uid, _ = struct.unpack('3i', peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
            elif hasattr(peer, 'getpeereid'):
                uid, _ = peer.getpeereid()
                pid = None
            elif sys.platform == 'darwin':
                # CPython on macOS need not expose socket.getpeereid. Query
                # the same kernel credentials via Darwin's libc ABI instead;
                # never replace authentication with our own UID or path owner.
                import ctypes
                try:
                    getpeereid = ctypes.CDLL(None, use_errno=True).getpeereid
                except (AttributeError, OSError) as error:
                    raise PermissionError('OS peer credentials unavailable') from error
                getpeereid.argtypes = [ctypes.c_int, ctypes.POINTER(ctypes.c_uint32),
                                      ctypes.POINTER(ctypes.c_uint32)]
                getpeereid.restype = ctypes.c_int
                native_uid, native_gid = ctypes.c_uint32(), ctypes.c_uint32()
                if getpeereid(peer.fileno(), ctypes.byref(native_uid), ctypes.byref(native_gid)) != 0:
                    error = ctypes.get_errno()
                    raise OSError(error, 'getpeereid failed')
                uid, pid = native_uid.value, None
            else:
                raise PermissionError('OS peer credentials unavailable')
            if uid != runtime_uid or (runtime_pid is not None and pid != runtime_pid):
                raise PermissionError('unauthenticated runtime peer')
            return peer
        except BaseException:
            peer.close()
            raise

    def __exit__(self, *_):
        if self.socket is not None:
            self.socket.close()
            if self.path.exists() and self.path.lstat().st_ino == self.inode:
                self.path.unlink()


def serve(surface, read_fd, write_fd, *, hello_id=None, configured=None, poll=None):
    """Run one already-authenticated connection (or test-only stdio adapter).

    The supervisor calls configured after hello_reply to publish effective grants.
    poll runs on the control thread for bounded updates and marshalled completions. Native I/O and
    the physical off-switch must not depend on this loop making progress.
    """
    old = {fd: os.get_blocking(fd) for fd in {read_fd, write_fd}}
    pending = Output()
    pending.append(surface.open(hello_id), surface.revocation)
    parser = Frames()
    # Read, but waiting for room to write what they cause. Reading goes on meanwhile: a runtime
    # that is blocked writing to us does not read what we write to it.
    received = deque()
    received_bytes = 0
    # Include incomplete parser storage in the 4 MiB input budget. One read
    # may cross it by at most 64 KiB; moving a completed frame from the parser
    # into received does not increase the retained payload total.
    max_received_bytes = 4 * MAX_FRAME
    was_ready = False
    blocked_since = None
    # Borrow socket descriptors only; stdio/pipe adapters still use read EOF.
    # Peeking leaves any next fragment in the kernel for the normal parser.
    try:
        peer = socket.socket(fileno=read_fd)
    except OSError:
        peer = None

    def ended():
        if surface.state == 'closed':
            return True
        if peer is not None:
            try:
                if not peer.recv(1, socket.MSG_PEEK):
                    parser.eof()
                    return True
            except BlockingIOError:
                pass
        return False

    try:
        for fd in old:
            os.set_blocking(fd, False)
        while True:
            if ended():
                return
            surface.backlog = len(pending.frames)
            if poll:
                poll()
            if ended():
                return
            surface.tick()
            pending.revoke(surface.revocation, killed=bool(surface._get('killed')))
            for raw in surface.drain():
                pending.append(raw, surface.revocation)
            if pending:
                if blocked_since is None:
                    blocked_since = time.monotonic()
                if time.monotonic() - blocked_since >= 3:
                    raise ProtocolError('blocked peer output')
            else:
                blocked_since = None
            can_read = (len(received) < 4096
                        and received_bytes + len(parser.buffer) < max_received_bytes)
            readable, writable, _ = select.select([read_fd] if can_read else [], [write_fd] if pending else [], [], .01)
            if writable:
                if ended():
                    return
                try:
                    sent = os.write(write_fd, pending.peek())
                except BlockingIOError:
                    sent = 0
                if sent:
                    pending.consume(sent)
                    blocked_since = None
            if readable:
                try:
                    data = os.read(read_fd, 65536)
                except BlockingIOError:
                    continue
                if not data:
                    parser.eof()
                    return
                frames = parser.feed(data)
                if frames:  # The peer is alive, even if its health has to wait its turn below.
                    surface.last_received = surface.now()
                received.extend(frames)
                received_bytes += sum(map(len, frames))
            while received and len(pending.frames) + len(surface.queue) < 64:
                if ended():
                    return
                raw = received.popleft()
                received_bytes -= len(raw)
                surface.receive(raw)
                if surface.state == 'ready' and not was_ready:
                    was_ready = True
                    if configured:
                        configured()
    finally:
        try:
            surface.disconnect()
        finally:
            if peer is not None:
                peer.detach()  # The supervisor retains ownership of read_fd.
            for fd, blocking in old.items():
                os.set_blocking(fd, blocking)

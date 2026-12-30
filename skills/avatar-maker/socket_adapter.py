"""Opt-in private Unix socket adapter for the four existing Producer tools."""
import argparse
import fcntl
import hashlib
import json
import multiprocessing
import os
import signal
import socket
import stat
import time
from pathlib import Path

from producer import Producer
from validate import Invalid, need, obj

MAX_FRAME = 256 * 1024
MAX_SCOPES = 64
DEADLINE = 14.0  # Leave room inside the caller's 15 second deadline.
TOOLS = frozenset(('avatar_make', 'avatar_edit', 'avatar_preview', 'avatar_current'))


def private_directory(path):
    st = path.lstat()
    need(stat.S_ISDIR(st.st_mode) and st.st_uid == os.getuid() and
         stat.S_IMODE(st.st_mode) == 0o700, 'private directory required')


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        need(key not in result, 'duplicate field')
        result[key] = value
    return result


def decode(raw):
    request = json.loads(raw.decode('utf-8'), object_pairs_hook=unique_object,
                         parse_constant=lambda _: (_ for _ in ()).throw(Invalid('constant')))
    obj(request, ('binding', 'name', 'arguments'))
    binding = obj(request['binding'], ('owner', 'cogent', 'conversation'))
    for key in ('owner', 'cogent'):
        need(isinstance(binding[key], str) and 1 <= len(binding[key]) <= 256, 'binding')
    chat = binding['conversation']
    need(isinstance(chat, str) and 1 <= len(chat) <= 64 and
         all(c.isascii() and (c.isalnum() or c == '-') for c in chat), 'binding')
    need(isinstance(request['name'], str) and request['name'] in TOOLS, 'tool')
    need(isinstance(request['arguments'], dict), 'arguments')
    return request


def execute(pipe, store, request):
    """A killable, one-request owner of the real SQLite connection."""
    try:
        with Producer(store, **request['binding']) as producer:
            response = producer.request(request['name'], request['arguments'])
        result = {'outcome': 'ok', 'response': response}
    except Invalid as error:
        # Existing Maker closed errors, never returned verbatim to the client.
        code = {'private draft quota reached': 'quota', 'selection quota reached': 'quota',
                'stale selection': 'conflict'}.get(str(error), 'invalid')
        result = {'outcome': code}
    except Exception:  # noqa: BLE001 - private fault details must not cross the wire
        result = {'outcome': 'unavailable'}
    try:
        raw = json.dumps(result, allow_nan=False, separators=(',', ':')).encode()
        pipe.send_bytes(raw if len(raw) <= MAX_FRAME else b'{"outcome":"unavailable"}')
    finally:
        pipe.close()


class Adapter:
    """One serialized listener; no retries, eviction, selection or person ingress.

    The supervisor supplies private directories and owns ancestor-path custody.
    Only trusted same-host callers may connect. Binding is a host fact, not auth.
    """

    def __init__(self, address, store):
        self.address, self.store = Path(address), Path(store)
        need(self.address.is_absolute() and self.store.is_absolute(), 'absolute paths required')
        private_directory(self.address.parent)
        private_directory(self.store)
        # One adapter per store, including across restarts/processes. No file is
        # unlinked to acquire the lock; the lock inode remains stable.
        fd = os.open(self.store / 'adapter.lock', os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
        self.lock = os.fdopen(fd, 'a')
        self.listener = None
        try:
            st = os.fstat(fd)
            need(stat.S_ISREG(st.st_mode) and st.st_uid == os.getuid() and
                 stat.S_IMODE(st.st_mode) == 0o600, 'private lock required')
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.listener = socket.socket(socket.AF_UNIX)
            # Never replace a pre-existing file, socket or symlink.
            self.listener.bind(str(self.address))
            self.identity = self.address.lstat().st_ino
            os.chmod(self.address, 0o600)
            self.listener.listen(8)
        except BaseException:
            self.close()
            raise

    def dispatch(self, request, remaining):
        if remaining <= 0:
            return b'{"outcome":"unavailable"}'
        scope = json.dumps([request['binding'][key] for key in
                            ('owner', 'cogent', 'conversation')], separators=(',', ':')).encode()
        directory = self.store / hashlib.sha256(scope).hexdigest()
        if not directory.exists():
            if sum(p.is_dir() for p in self.store.iterdir()) >= MAX_SCOPES:
                return b'{"outcome":"quota"}'
            directory.mkdir(mode=0o700)
        private_directory(directory)
        # Spawn avoids inheriting listener sockets or lock descriptors. A held
        # validation/SQLite operation cannot hold the server beyond its deadline.
        context = multiprocessing.get_context('spawn')
        incoming, outgoing = context.Pipe(duplex=False)
        child = context.Process(target=execute, args=(outgoing, directory, request))
        try:
            child.start()
            outgoing.close()
            if not incoming.poll(max(0, remaining)):
                return b'{"outcome":"unavailable"}'
            return incoming.recv_bytes(MAX_FRAME)
        finally:
            if child.pid is not None:
                if child.is_alive():
                    child.kill()
                child.join()
                child.close()
            incoming.close()
            outgoing.close()

    def handle(self, connection):
        end = time.monotonic() + DEADLINE
        raw = bytearray()
        try:
            while True:
                connection.settimeout(max(0.001, end - time.monotonic()))
                part = connection.recv(min(65536, MAX_FRAME + 1 - len(raw)))
                if not part:
                    break
                raw.extend(part)
                need(len(raw) <= MAX_FRAME, 'frame too large')
            request = decode(raw)
            answer = self.dispatch(request, end - time.monotonic())
        except (Invalid, ValueError, UnicodeError, RecursionError):
            answer = b'{"outcome":"invalid"}'
        except Exception:  # noqa: BLE001 - fail closed without logging private payloads
            answer = b'{"outcome":"unavailable"}'
        try:
            connection.settimeout(max(0.001, end - time.monotonic()))
            connection.sendall(answer)
        except OSError:
            pass  # Ambiguous delivery: never retry a possibly committed edit.

    def serve(self):
        while True:
            connection, _ = self.listener.accept()
            with connection:
                self.handle(connection)

    def close(self):
        if self.listener is not None:
            self.listener.close()
            self.listener = None
        if hasattr(self, 'identity'):
            try:
                if self.address.lstat().st_ino == self.identity:
                    self.address.unlink()
            except FileNotFoundError:
                pass
        self.lock.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--socket', required=True, type=Path)
    parser.add_argument('--store', required=True, type=Path)
    args = parser.parse_args()

    def stop(*_):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, stop)
    try:
        with Adapter(args.socket, args.store) as adapter:
            adapter.serve()
    except KeyboardInterrupt:
        pass


if __name__ == '__main__':
    main()

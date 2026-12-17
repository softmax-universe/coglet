"""The cogent's outbound WebSocket to the AIDE 2 relay (softmax-universe/aide-sdk PROTOCOL.md)."""
from contextlib import suppress
import json
import logging
import queue
import threading
import time
from pathlib import Path
import socket as sockets
from urllib.parse import urlsplit
from uuid import UUID

from websockets.exceptions import ConnectionClosed
from websockets.sync.client import connect

log = logging.getLogger('coglet_aide')
MAX_MESSAGE = 1_048_576
MAX_FRAME = 8 * MAX_MESSAGE     # The relay rewrites an app's JSON, and may lengthen it, before we see it.
QUEUED = 256
STALLED = 20    # Seconds in one write before the relay is given up.


def dumps(value):
    """Compact JSON, or ValueError for what JSON cannot carry (non-finite numbers, lone surrogates)."""
    text = json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(',', ':'))
    text.encode()
    return text


def bootstrap(path):
    """(URL, credential) from the file Softmax writes into a workspace."""
    data = json.loads(Path(path).read_text())
    if 'frontend_bindings' in data:
        # They admit some connections and refuse others. Ignoring them would admit everyone.
        raise ValueError('per-connection frontend bindings are not supported')
    parts = urlsplit(data['platform_url'])
    local = parts.hostname in ('localhost', '127.0.0.1', '::1')
    if parts.scheme != 'https' and not (parts.scheme == 'http' and local) or '@' in parts.netloc:
        raise ValueError('the platform URL must be https, without a login')
    base = f'{"ws" if parts.scheme == "http" else "wss"}://{parts.netloc}{parts.path.rstrip("/")}'
    token = data['credential']
    if type(token) is not str or not token:
        raise ValueError('no workspace credential')
    return f'{base}/v2/workspaces/{UUID(data["workspace_id"])}/aide/2/backend', token


class Relay:
    """Stays connected from creation to `stop`. Its thread dials and writes; the caller reads."""

    def __init__(self, path, url, *, retry=1.0):
        self.path, self.url, self.retry = path, url, retry
        self.socket = None              # Set while bound. The reader clears it, so it misses no message.
        self.outgoing = queue.Queue(QUEUED)
        self.writing = None             # Since when the thread has been in one write.
        self.stopped = threading.Event()
        threading.Thread(target=self._run, daemon=True).start()

    def stop(self):
        self.stopped.set()
        self.socket = None

    def take(self):
        """The next (app, message); (None, None) where a connection ended; None if there is nothing yet."""
        if self.socket is None:
            return None
        since = self.writing
        if since is not None and time.monotonic() - since > STALLED:
            # The relay stopped reading, and the keepalive that would notice waits behind our write.
            with suppress(OSError):     # It may have been shut already.
                self.socket.socket.shutdown(sockets.SHUT_RDWR)
        try:
            frame = json.loads(self.socket.recv(timeout=0, decode=False))
            return frame['frontend_id'], dict(frame['message'])
        except TimeoutError:
            return None
        except ConnectionClosed as exc:
            log.warning('AIDE relay: %s', exc)
            self.outgoing = queue.Queue(QUEUED)
            self.socket = None
            return None, None
        except (ValueError, KeyError, TypeError, RecursionError):
            return '', {}   # Not a message. No app has an empty id.

    def send(self, app, message):
        """Queue one JSON-RPC message. False if it was not queued, and so cannot arrive."""
        text = dumps({'jsonrpc': '2.0', **message})
        if self.socket is None or len(text.encode()) > MAX_MESSAGE:
            return False
        try:
            self.outgoing.put_nowait(f'{{"frontend_id":{dumps(app)},"message":{text}}}')
            return True
        except queue.Full:
            return False

    def _run(self):
        wait = self.retry
        while not self.stopped.is_set():
            try:
                self._connection()
                wait = self.retry
            except Exception as exc:    # A bad file, network or credential may be put right: keep trying.
                log.warning('AIDE relay: %s: %s', type(exc).__name__, exc)
            self.stopped.wait(wait)
            wait = min(wait * 2, 30)

    def _connection(self):
        url, token = bootstrap(self.path)   # Read every time, so that the credential can be rotated.
        if url != self.url:
            raise ValueError('the workspace changed; restart the adapter')
        with connect(url, subprotocols=['aide.2'], compression=None, close_timeout=2,
                     max_size=MAX_FRAME) as socket:
            if self.stopped.is_set():
                return  # A later relay may be bound by now, and binding would replace it.
            socket.send(dumps({'auth': {'token': token}}))
            if json.loads(socket.recv(timeout=10))['binding']['version'] != '2':
                raise ValueError('not AIDE 2')
            log.info('bound to AIDE 2')
            outgoing, self.socket = self.outgoing, socket
            while self.socket is socket and not self.stopped.is_set():
                try:
                    text = outgoing.get(timeout=0.2)
                    self.writing = time.monotonic()
                    socket.send(text)
                except (queue.Empty, ConnectionClosed):
                    pass
                finally:
                    self.writing = None

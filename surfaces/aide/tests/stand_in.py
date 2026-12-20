"""A stand-in for Softmax's AIDE 2 relay, with the apps on its far side. Written from PROTOCOL.md."""
import json
import queue
import threading
import uuid

from websockets.exceptions import ConnectionClosed
from websockets.sync.server import serve

TOKEN = 'test-credential'


class RelayStandIn:
    def __init__(self):
        self.accepts = {TOKEN}
        self.tokens = []
        self.path = None
        self.backend = None
        self.bound = threading.Event()
        self.received = queue.Queue()
        self.server = serve(self._backend, '127.0.0.1', 0, subprotocols=['aide.2'], max_size=1_048_576 + 256)
        self.url = 'http://127.0.0.1:%d' % self.server.socket.getsockname()[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def _backend(self, socket):
        self.path = socket.request.path
        token = json.loads(socket.recv(timeout=5))['auth']['token']
        self.tokens.append(token)
        if token not in self.accepts:
            return socket.close(1008)
        socket.send(json.dumps({'binding': {'backend_id': str(uuid.uuid4()), 'version': '2',
                                            'max_message_bytes': 1_048_576}}))
        self.backend = socket
        self.bound.set()
        try:
            for raw in socket:
                frame = json.loads(raw)
                assert set(frame) == {'frontend_id', 'message'} and frame['message']['jsonrpc'] == '2.0'
                self.received.put((frame['frontend_id'], frame['message']))
        except ConnectionClosed:
            pass
        finally:
            if self.backend is socket:
                self.bound.clear()

    def deliver(self, app, message):
        self.backend.send(json.dumps({'frontend_id': app, 'trace_context': {'traceparent': 'x'},
                                      'message': {'jsonrpc': '2.0', **message}}))

    def next(self, timeout=10):
        return self.received.get(timeout=timeout)

    def close(self):
        self.server.shutdown()


class App:
    """One app's connection, as the AIDE SDK would hold it."""

    def __init__(self, relay):
        self.relay, self.id = relay, str(uuid.uuid4())

    def ask(self, method, params=None, *, key=None):
        key = key or str(uuid.uuid4())
        self.relay.deliver(self.id, {'id': key, 'method': method, 'params': params or {}})
        return key

    def answer(self, key, **body):
        self.relay.deliver(self.id, {'id': key, **body})

    def close(self):
        self.relay.deliver(self.id, {'id': str(uuid.uuid4()), 'method': 'frontend.closed'})

    def hear(self, wanted, timeout=10):
        """The next message to this app for which `wanted` is true."""
        while True:
            app, message = self.relay.next(timeout)
            assert app == self.id
            if wanted(message):
                return message

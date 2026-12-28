"""Deterministic backpressure tests of serve's input storage, not schema validation."""
from collections import deque

import pytest

from coglet_surface.codec import encode
from coglet_surface.surface import MAX_FRAME
import coglet_surface.transport as transport


@pytest.mark.parametrize('payload_size', [MAX_FRAME, MAX_FRAME - 37])
def test_serve_bounds_input_bytes_and_resumes(monkeypatch, payload_size):
    # The adapter double isolates transport storage from action validation and
    # ledger costs. Existing live-serve tests cover real actions and outcomes.
    health = encode('surface::surface-message', dict(type='health', body=dict(
        state='ready', clock=0, pending=0, correlation_id='0' * 32)))
    requests = [i.to_bytes(4, 'big') + b'x' * (payload_size - 4) for i in range(12)]
    requests.insert(6, health)
    requests.extend([b'tail-one', b'tail-two'])
    wire = b''.join(transport.frame(raw) for raw in requests)
    waiting = deque()
    dispatched = []
    outputs = []
    parser = None
    cursor = 0
    blocked = True
    paused = 0
    peak = 0
    read_sizes = []
    original_frames = transport.Frames

    class Frames(original_frames):
        def __init__(self):
            super().__init__()
            nonlocal parser
            parser = self

        def feed(self, data):
            result = super().feed(data)
            waiting.extend(result)
            return result

    class Adapter:
        state = 'ready'
        revocation = 0
        last_received = None
        backlog = 0

        def __init__(self):
            # Enough notifications to prevent dispatch while output is held.
            self.queue = deque([health] * 64)

        def open(self, hello_id):
            return health

        def now(self):
            return 0

        def tick(self):
            pass

        def _get(self, key):
            return False

        def drain(self):
            while self.queue:
                yield self.queue.popleft()

        def receive(self, raw):
            assert raw == waiting.popleft()
            dispatched.append(raw)
            self.queue.append(health)  # One response per request, never dropped.

        def disconnect(self):
            self.state = 'closed'

    adapter = Adapter()

    def select(readers, writers, errors, timeout):
        nonlocal blocked, paused, peak
        retained = sum(map(len, waiting)) + len(parser.buffer)
        peak = max(peak, retained)
        assert retained < 4 * MAX_FRAME + 65536
        assert bool(readers) == (len(waiting) < 4096 and retained < 4 * MAX_FRAME)
        if blocked and not readers:
            paused += 1
            assert len(dispatched) == 0
            if payload_size < MAX_FRAME:
                # Incomplete fifth frame must count, not just completed frames.
                assert parser.buffer
                assert sum(map(len, waiting)) < 4 * MAX_FRAME
            if paused == 3:
                blocked = False
        if cursor == len(wire) and not waiting and not writers:
            adapter.state = 'closed'
        return (readers if cursor < len(wire) else [], writers, [])

    def read(fd, size):
        nonlocal cursor
        assert fd == 10 and size == 65536
        # Split the first header, then cross payload/header boundaries and
        # coalesce the final small requests and heartbeat with larger frames.
        take = 2 if cursor == 0 else size
        data = wire[cursor:cursor + take]
        cursor += len(data)
        read_sizes.append(len(data))
        return data

    def write(fd, data):
        assert fd == 11
        if blocked:
            raise BlockingIOError
        outputs.append(bytes(data))
        return len(data)

    def no_socket(*args, **kwargs):
        raise OSError('pipe adapter')

    monkeypatch.setattr(transport, 'Frames', Frames)
    monkeypatch.setattr(transport.socket, 'socket', no_socket)
    monkeypatch.setattr(transport.os, 'get_blocking', lambda fd: True)
    monkeypatch.setattr(transport.os, 'set_blocking', lambda fd, value: None)
    monkeypatch.setattr(transport.os, 'read', read)
    monkeypatch.setattr(transport.os, 'write', write)
    monkeypatch.setattr(transport.select, 'select', select)
    transport.serve(adapter, 10, 11)
    assert paused == 3
    assert 4 * MAX_FRAME <= peak < 4 * MAX_FRAME + 65536
    assert cursor == len(wire)
    assert dispatched == requests
    assert not waiting and not parser.buffer
    assert adapter.last_received == 0
    assert read_sizes[0] == 2
    assert b''.join(outputs) == transport.frame(health) * (65 + len(requests))

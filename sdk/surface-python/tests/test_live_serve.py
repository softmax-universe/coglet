"""Real-clock transport qualification, distinct from functional fixture time."""
import json
from pathlib import Path
import socket
import threading
import time

import pytest

from coglet_surface.codec import decode, encode
from coglet_surface.reference import ReferenceDevice
from coglet_surface.surface import ProtocolError, Surface
from coglet_surface.transport import frame, serve

@pytest.mark.parametrize('tail', [b'', b'\x00\x00'])
def test_live_serve_drops_coalesced_batch_after_client_close(tmp_path, monkeypatch, tail):
    import os
    import coglet_surface.transport as transport
    from test_surface import SURFACE, COGLET, CID

    client, server = socket.socketpair()
    writes_after_close = []
    received = []
    original_write = os.write
    original_feed = transport.Frames.feed
    closed = False

    def write(fd, data):
        if fd == server.fileno() and closed:
            writes_after_close.append(bytes(data))
        return original_write(fd, data)

    def feed(parser, data):
        # Both complete messages (and an optional incomplete fragment) have
        # left the kernel before the peer closes. No sleep/socket race.
        result = original_feed(parser, data)
        if result:
            nonlocal closed
            # Consume hello before close so this is orderly EOF, not reset.
            client.recv(65536)
            client.close()
            closed = True
        return result

    monkeypatch.setattr(transport.os, 'write', write)
    monkeypatch.setattr(transport.Frames, 'feed', feed)
    surface = Surface(SURFACE, {COGLET}, tmp_path / 'ledger', create=True,
                      clock=lambda: 0, stop=lambda: None)
    original_receive = surface.receive
    def receive(raw):
        received.append(raw)
        original_receive(raw)
    surface.receive = receive
    reply = frame(encode(WIRE, dict(type='hello_reply', body=dict(
        selection={'version': '0.1'}, correlation_id=CID))))
    client.sendall(reply + reply + tail)
    try:
        if tail:
            with pytest.raises(ProtocolError, match='EOF mid-frame'):
                serve(surface, server.fileno(), server.fileno(), hello_id=CID)
        else:
            serve(surface, server.fileno(), server.fileno(), hello_id=CID)
        assert received == []
        assert writes_after_close == []
        assert surface.state == 'closed'
    finally:
        surface.close()
        client.close()
        server.close()


@pytest.mark.parametrize('partial', [False, True])
def test_live_serve_drops_queued_output_on_client_close(tmp_path, monkeypatch, partial):
    import os
    import coglet_surface.transport as transport
    from test_surface import SURFACE, COGLET, CID

    client, server = socket.socketpair()
    client.settimeout(5)
    surface = Surface(SURFACE, {COGLET}, tmp_path / 'ledger', create=True,
                      clock=lambda: 0, stop=lambda: None)
    original_write = os.write
    closed = False
    writes_after_close = []
    fragments = []

    def close_client():
        nonlocal closed
        client.close()
        closed = True

    def configured():
        # Hello was written before negotiation. Consume it before orderly close.
        hello = client.recv(65536)
        assert decode(WIRE, hello[4:])['type'] == 'hello'
        if not partial:
            close_client()  # Capabilities are still in Surface.queue.

    def write(fd, data):
        if fd != server.fileno():
            return original_write(fd, data)
        if closed:
            writes_after_close.append(bytes(data))
        if partial and surface.state == 'ready':
            # A real one-byte write leaves the rest of this framed capability
            # in Output's encoder. Closing must drop, not finish, that frame.
            sent = original_write(fd, data[:1])
            fragments.append(client.recv(sent))
            close_client()
            return sent
        return original_write(fd, data)

    monkeypatch.setattr(transport.os, 'write', write)
    client.sendall(frame(encode(WIRE, dict(type='hello_reply', body=dict(
        selection={'version': '0.1'}, correlation_id=CID)))))
    try:
        serve(surface, server.fileno(), server.fileno(), hello_id=CID, configured=configured)
        assert closed
        assert writes_after_close == []
        assert fragments == ([b'\x00'] if partial else [])
        assert surface.state == 'closed'
    finally:
        surface.close()
        client.close()
        server.close()


ROOT = Path(__file__).resolve().parents[3]
WIRE = 'surface::surface-message'


@pytest.mark.parametrize('local_kill', [False, True])
def test_live_serve_polls_expiry_health_silence_and_kill(tmp_path, local_kill):
    config = json.loads((ROOT / 'spec/fixtures/surface/adapter-config.json').read_text())
    client, server = socket.socketpair()
    client.settimeout(5)  # Infrastructure bound; no claim of device response latency.
    errors = []
    stopped = threading.Event()

    def run():
        origin = time.monotonic_ns()
        clock = lambda: (time.monotonic_ns() - origin) // 1000
        device = ReferenceDevice(config, clock)
        def stop():
            device.stop()
            stopped.set()
        with server:
            surface = Surface(config['surface'], {g['coglet'] for g in config['grant']['entries']},
                tmp_path / 'ledger', create=True, clock=clock, stop=stop)
            try:
                device.install(surface, sorted({op for g in config['grant']['entries'] for op in g['operations']}))
                negotiated = [None]
                killed = [False]
                def configured():
                    entries = [dict(g, expires=clock() + 150_000) for g in config['grant']['entries']]
                    surface.grant(entries)
                    negotiated[0] = clock()
                def poll():
                    device.tick()
                    if local_kill and negotiated[0] is not None and not killed[0] and clock() - negotiated[0] >= 100_000:
                        killed[0] = True
                        surface.kill('local off-switch')
                serve(surface, server.fileno(), server.fileno(),
                      hello_id=config['hello']['body']['correlation_id'], configured=configured, poll=poll)
            except BaseException as exc:
                errors.append(exc)
            finally:
                surface.close()

    def exact(size):
        data = b''
        while len(data) < size:
            chunk = client.recv(size - len(data))
            if not chunk:
                raise EOFError
            data += chunk
        return data

    thread = threading.Thread(target=run)
    thread.start()
    try:
        hello = decode(WIRE, exact(int.from_bytes(exact(4), 'big')))
        assert hello['type'] == 'hello'
        client.sendall(frame(encode(WIRE, dict(type='hello_reply', body=dict(
            selection={'version': '0.1'}, correlation_id=hello['body']['correlation_id'])))))
        observed = []
        try:
            while True:
                observed.append(decode(WIRE, exact(int.from_bytes(exact(4), 'big'))))
        except EOFError:
            pass
        assert any(m['type'] == 'health' for m in observed), observed
        if local_kill:
            assert any(m['type'] == 'kill' for m in observed), observed
            assert any(m['type'] == 'health' and m['body']['state'] == 'stopped' for m in observed)
        else:
            assert any(m['type'] == 'grants' and not m['body']['entries'] for m in observed), observed
        assert stopped.is_set()
    finally:
        client.close()
        thread.join(timeout=5)
    assert not thread.is_alive()
    assert len(errors) == 1 and isinstance(errors[0], ProtocolError), errors
    assert str(errors[0]) == 'peer heartbeat timeout'


def test_serve_finishes_a_burst_larger_than_its_output_queue(tmp_path):
    from coglet_surface.surface import Operation
    from coglet_surface.transport import Frames
    from test_surface import SURFACE, COGLET, CID
    client, server = socket.socketpair()
    client.settimeout(10)
    surface = Surface(SURFACE, {COGLET}, tmp_path / 'ledger', create=True,
                      clock=lambda: time.monotonic_ns() // 1000, stop=lambda: None)
    surface.register(Operation('expression.set_expression', 'expression.control', 'action',
        'expression::set-expression', 'surface::empty-map', ('display.face',),
        lambda args, context: None, lambda args, context: {}))
    configured, outcomes = threading.Event(), []

    def send(*messages):
        client.sendall(b''.join(frame(encode(WIRE, dict(type=kind, body=body))) for kind, body in messages))

    def runtime():
        try:
            send(('hello_reply', dict(selection={'version': '0.1'}, correlation_id=CID)))
            assert configured.wait(10)
            send(*(('act', dict(grant_epoch=1, action=dict(
                id=f'{i:032x}', coglet=COGLET, capability='expression.set_expression',
                args=dict(expression='listening', intensity=500, duration_ms=1000),
                deadline=surface.clock() + 30_000_000, correlation_id=f'{i:032x}'))) for i in range(300)))
            parser = Frames()
            while len(outcomes) < 300 and (data := client.recv(65536)):
                outcomes.extend(m['body']['payload'] for raw in parser.feed(data)
                                if (m := decode(WIRE, raw))['type'] == 'event')
        finally:
            client.close()

    def configure():
        surface.grant([dict(coglet=COGLET, operations=['expression.set_expression'],
                            resources=['display.face'], expires=surface.now() + 60_000_000)])
        configured.set()

    peer = threading.Thread(target=runtime)
    peer.start()
    try:
        serve(surface, server.fileno(), server.fileno(), hello_id=CID, configured=configure)
    except ConnectionError:
        pass    # The peer may leave a last frame unread.
    finally:
        peer.join(10)
        surface.close()
        server.close()
    assert [(int(o['id'], 16), o['status']) for o in outcomes] == [(i, 'succeeded') for i in range(300)]


def test_serve_keeps_a_slow_peer_that_still_sends_health(tmp_path, monkeypatch):
    import coglet_surface.transport as transport
    from test_surface import SURFACE, COGLET, CID
    client, server = socket.socketpair()
    now = [0]
    surface = Surface(SURFACE, {COGLET}, tmp_path / 'ledger', create=True, clock=lambda: now[0], stop=lambda: None)
    health = encode(WIRE, dict(type='health', body=dict(state='ready', clock=0, pending=0, correlation_id=CID)))
    client.sendall(frame(encode(WIRE, dict(type='hello_reply', body=dict(
        selection={'version': '0.1'}, correlation_id=CID)))))
    original = transport.Output.consume

    def consume(output, count):
        original(output, count)
        if surface.state == 'ready':    # The peer takes a second over each frame, with 100 more behind it.
            while len(output.frames) < 100:
                output.append(health, surface.revocation)
            now[0] += 1_000_000
            client.sendall(frame(health))
            if now[0] == 10_000_000:
                surface.disconnect()
    monkeypatch.setattr(transport.Output, 'consume', consume)
    with client, server:
        serve(surface, server.fileno(), server.fileno(), hello_id=CID)
    surface.close()
    assert now[0] == 10_000_000

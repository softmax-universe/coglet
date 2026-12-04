"""Wire-level deferred-read lifecycle; no guest or physical-device claim."""
from dataclasses import replace

import pytest

from coglet_surface import DEFERRED_READ, Operation, Rejection, Surface
from coglet_surface.codec import decode, encode

SURFACE = 'surface:' + 'a' * 64
COGLET = 'coglet:' + 'b' * 64
CID = '1' * 32
VALUE = {'expression': 'listening', 'intensity': 500, 'remaining_ms': 100}


def frames(surface):
    return [decode('surface::surface-message', raw) for raw in surface.drain()]


def setup(tmp_path, *, create=True):
    contexts, prepared, stopped = [], [], []
    clock = [0]
    policy = [True]

    def prepare(args, context):
        prepared.append(context)
        if callable(policy[0]):
            policy[0]()
        if not policy[0]:
            raise Rejection('permission_denied')

    def execute(args, context):
        contexts.append(context)
        return DEFERRED_READ

    surface = Surface(SURFACE, {COGLET}, tmp_path / 'reads.db', create=create,
                      clock=lambda: clock[0], stop=lambda: stopped.append(True))
    surface.register(Operation('expression.state', 'expression.control', 'read',
        'surface::empty-map', 'expression::expression-state', ('display.face',),
        prepare, execute))
    negotiate(surface)
    return surface, contexts, prepared, clock, policy


def negotiate(surface):
    surface.open(CID)
    surface.receive(encode('surface::surface-message', {'type': 'hello_reply', 'body': {
        'selection': {'version': '0.1'}, 'correlation_id': CID}}))
    surface.grant([{'coglet': COGLET, 'operations': ['expression.state'],
                    'resources': ['display.face'], 'expires': 2_000_000}])
    surface.drain()


def read(surface, cid=CID, **changes):
    body = dict(coglet=COGLET, capability='expression.state', args={},
                deadline=1_000_000, correlation_id=cid, grant_epoch=surface._get('epoch'))
    body.update(changes)
    surface.receive(encode('surface::surface-message', {'type': 'read', 'body': body}))
    return frames(surface)


def test_deferred_wire_reply_is_later_once_and_original_context_bound(tmp_path):
    surface, contexts, prepared, _, _ = setup(tmp_path)
    try:
        assert read(surface) == []
        context = contexts[0]
        assert not surface.complete_read(replace(context), value=VALUE)
        assert frames(surface) == []
        assert surface.complete_read(context, value=VALUE)
        reply = frames(surface)
        assert len(reply) == 1
        assert reply[0]['type'] == 'read_reply'
        assert reply[0]['body'] == dict(correlation_id=CID, ok=True, value=VALUE, snapshot=1)
        assert not surface.complete_read(context, value=VALUE)
        assert frames(surface) == []
        assert len(contexts) == 1 and len(prepared) == 2
    finally:
        surface.close()


@pytest.mark.parametrize('cut', ['grant', 'remove', 'kill', 'disconnect', 'reconnect', 'close'])
def test_authority_cuts_purge_pending_and_late_success(tmp_path, cut):
    surface, contexts, _, _, _ = setup(tmp_path)
    try:
        assert read(surface) == []
        old = contexts[0]
        if cut == 'grant':
            surface.grant([])
        elif cut == 'remove':
            surface.remove('expression.state')
        elif cut == 'kill':
            surface.kill('local stop')
        elif cut == 'close':
            surface.close()
        else:
            surface.disconnect()
            if cut == 'reconnect':
                negotiate(surface)
                assert read(surface) == []  # Same correlation on a fresh epoch.
        surface.drain()
        assert not surface.complete_read(old, value=VALUE)
        assert frames(surface) == []
        if cut == 'reconnect':
            assert surface.complete_read(contexts[-1], value=VALUE)
            assert frames(surface)[0]['body']['ok']
    finally:
        surface.close()


@pytest.mark.parametrize('cut,code', [('policy', 'permission_denied'),
    ('deadline', 'deadline_exceeded'), ('output', 'internal'), ('error', 'unavailable'),
    ('resource', 'permission_denied'), ('owner', 'permission_denied')])
def test_completion_revalidates_original_output_and_current_authority(tmp_path, cut, code):
    surface, contexts, _, clock, policy = setup(tmp_path)
    try:
        assert read(surface) == []
        value, error = VALUE, None
        if cut == 'policy':
            policy[0] = False
        elif cut == 'deadline':
            clock[0] = 1_000_000
        elif cut == 'output':
            value = {'wrong': 'sibling output'}
        elif cut == 'error':
            error = Rejection('unavailable').error
        elif cut == 'resource':
            surface.grants[0]['resources'].clear()
        elif cut == 'owner':
            surface.grants[0]['coglet'] = 'coglet:' + 'c' * 64
        assert surface.complete_read(contexts[0], value=value, error=error)
        body = frames(surface)[0]['body']
        assert body['correlation_id'] == CID and not body['ok']
        assert body['error']['code'] == code
        assert 'value' not in body
    finally:
        surface.close()


def test_tick_expires_once_without_callback_or_resampling(tmp_path):
    surface, contexts, _, clock, _ = setup(tmp_path)
    try:
        assert read(surface) == []
        clock[0] = 1_000_000
        surface.tick()
        replies = [f for f in frames(surface) if f['type'] == 'read_reply']
        assert len(replies) == 1 and replies[0]['body']['error']['code'] == 'deadline_exceeded'
        assert not surface.complete_read(contexts[0], value=VALUE)
        surface.tick()
        assert not [f for f in frames(surface) if f['type'] == 'read_reply']
        assert len(contexts) == 1
    finally:
        surface.close()


def test_pending_bound_refuses_before_callback_and_frees_on_completion(tmp_path):
    surface, contexts, _, _, _ = setup(tmp_path)
    try:
        for i in range(128):
            assert read(surface, f'{i:032x}') == []
        reply = read(surface, 'f' * 32)
        assert reply[0]['body']['error']['code'] == 'resource_exhausted'
        assert len(contexts) == 128
        surface.complete_read(contexts[0], value=VALUE)
        surface.drain()
        assert read(surface, 'e' * 32) == []
        assert len(contexts) == 129
    finally:
        surface.close()


def test_reopen_does_not_recover_or_resample_pending_read(tmp_path):
    surface, contexts, _, _, _ = setup(tmp_path)
    assert read(surface) == []
    old = contexts[0]
    surface.close()
    surface, contexts, _, _, _ = setup(tmp_path, create=False)
    try:
        assert contexts == []
        assert not surface.complete_read(old, value=VALUE)
        assert frames(surface) == []
    finally:
        surface.close()


@pytest.mark.parametrize('valid', [True, False])
def test_pinned_extension_deferred_output_uses_original_rule(tmp_path, valid):
    from test_contract_profile import catalog, negotiate as start, grant, request, P02
    surface = Surface(SURFACE, {COGLET}, tmp_path / 'pinned.db', create=True,
        clock=lambda: 0, stop=lambda: None, contract_profile=P02, trusted_catalog=catalog())
    contexts = []
    binding = surface.trusted_catalog.artifact['operations']['softmax.app.state']
    surface.register(Operation('softmax.app.state', binding['entry'], 'read',
        binding['input'], binding['output'], (), lambda a, c: None,
        lambda a, c: contexts.append(c) or DEFERRED_READ))
    try:
        start(surface)
        grant(surface, ['softmax.app.state'])
        assert request(surface, 'read', 'softmax.app.state', {'id': 3})[1] == []
        value = {'title': 'private vision result'} if valid else {}
        assert surface.complete_read(contexts[0], value=value)
        body = surface.drain()[0]
        from coglet_surface.codec import decode_profile
        reply = decode_profile(body)['body']
        assert reply['ok'] is valid
        assert ('value' in reply) is valid
    finally:
        surface.close()


def test_serve_delivers_later_read_without_blocking_other_calls(tmp_path):
    import socket
    import threading
    from coglet_surface.transport import frame, serve

    client, peer = socket.socketpair()
    client.settimeout(5)
    released, contexts, errors = threading.Event(), [], []

    def run():
        surface = Surface(SURFACE, {COGLET}, tmp_path / 'socket.db', create=True,
                          clock=lambda: 0, stop=lambda: None)
        def execute(args, context):
            if context.correlation_id == CID:
                contexts.append(context)
                return DEFERRED_READ
            return VALUE
        surface.register(Operation('expression.state', 'expression.control', 'read',
            'surface::empty-map', 'expression::expression-state', ('display.face',),
            lambda a, c: None, execute))
        def configured():
            surface.grant([{'coglet': COGLET, 'operations': ['expression.state'],
                            'resources': ['display.face'], 'expires': 2_000_000}])
        def poll():
            if released.is_set() and contexts:
                surface.complete_read(contexts.pop(), value=VALUE)
        try:
            serve(surface, peer.fileno(), peer.fileno(), hello_id=CID,
                  configured=configured, poll=poll)
        except BaseException as exc:
            errors.append(exc)
        finally:
            surface.close()
            peer.close()

    def exact(n):
        data = b''
        while len(data) < n:
            chunk = client.recv(n - len(data))
            assert chunk, 'unexpected EOF'
            data += chunk
        return data
    def receive():
        return decode('surface::surface-message', exact(int.from_bytes(exact(4), 'big')))
    def send(kind, body):
        client.sendall(frame(encode('surface::surface-message', dict(type=kind, body=body))))

    thread = threading.Thread(target=run)
    thread.start()
    try:
        assert receive()['type'] == 'hello'
        send('hello_reply', dict(selection={'version': '0.1'}, correlation_id=CID))
        assert receive()['type'] == 'capabilities'
        grants = receive()
        assert grants['type'] == 'grants'
        for cid in [CID, '2' * 32]:
            send('read', dict(coglet=COGLET, capability='expression.state', args={},
                deadline=1_000_000, correlation_id=cid, grant_epoch=grants['body']['epoch']))
        second = receive()
        assert second['type'] == 'read_reply'
        assert second['body']['correlation_id'] == '2' * 32 and second['body']['ok']
        released.set()
        first = receive()
        assert first['type'] == 'read_reply'
        assert first['body']['correlation_id'] == CID and first['body']['ok']
        assert first['body']['snapshot'] > second['body']['snapshot']
    finally:
        client.close()
        thread.join(5)
    assert not thread.is_alive()
    assert errors == []


@pytest.mark.parametrize('expired_at,code', [(1_000_000, 'deadline_exceeded'),
    (2_000_000, 'permission_denied')])
def test_error_validation_delay_does_not_disclose_expired_diagnostics(tmp_path, monkeypatch, expired_at, code):
    import coglet_surface.surface as implementation
    surface, contexts, _, clock, _ = setup(tmp_path)
    try:
        assert read(surface) == []
        diagnostic = Rejection('unavailable', 'private native diagnostic').error
        original_validate = implementation.validate
        def delayed_validate(rule, value, *args):
            result = original_validate(rule, value, *args)
            if rule == 'common::error' and value is diagnostic:
                clock[0] = expired_at
            return result
        monkeypatch.setattr(implementation, 'validate', delayed_validate)
        assert surface.complete_read(contexts[0], error=diagnostic)
        body = frames(surface)[0]['body']
        assert not body['ok'] and body['error']['code'] == code
        assert body['error']['message'] == 'operation refused'
        assert 'private' not in str(body)
    finally:
        surface.close()


@pytest.mark.parametrize('expired_at,code', [(1_000_000, 'deadline_exceeded'),
    (2_000_000, 'permission_denied')])
def test_prepare_diagnostic_is_sanitized_if_callback_crosses_expiry(tmp_path, expired_at, code):
    surface, contexts, _, clock, policy = setup(tmp_path)
    try:
        assert read(surface) == []
        def refuse():
            clock[0] = expired_at
            raise Rejection('unavailable', 'private prepare diagnostic')
        policy[0] = refuse
        assert surface.complete_read(contexts[0], value=VALUE)
        body = frames(surface)[0]['body']
        assert body['error']['code'] == code
        assert body['error']['message'] == 'operation refused'
        assert 'private' not in str(body) and 'value' not in body
    finally:
        surface.close()


@pytest.mark.parametrize('result', ['success', 'error'])
@pytest.mark.parametrize('cut,code', [('deadline', 'deadline_exceeded'),
    ('grant', 'permission_denied'), ('resource', 'permission_denied')])
def test_authority_is_sampled_after_wire_encoding(tmp_path, result, cut, code):
    surface, contexts, _, clock, _ = setup(tmp_path)
    try:
        assert read(surface) == []
        original_message = surface._message
        def delayed_message(kind, body):
            raw = original_message(kind, body)
            if kind == 'read_reply':
                if cut == 'resource':
                    surface.grants[0]['resources'].clear()
                else:
                    clock[0] = 1_000_000 if cut == 'deadline' else 2_000_000
            return raw
        surface._message = delayed_message
        error = Rejection('unavailable', 'private adapter diagnostic').error if result == 'error' else None
        assert surface.complete_read(contexts[0], value=VALUE, error=error)
        body = frames(surface)[0]['body']
        assert not body['ok'] and body['error']['code'] == code
        assert body['error']['message'] == 'operation refused'
        assert 'value' not in body and 'private' not in str(body)
    finally:
        surface.close()


def test_full_pending_expiry_keeps_health_and_all_replies_across_ticks(tmp_path):
    surface, contexts, _, clock, _ = setup(tmp_path)
    try:
        for i in range(128):
            assert read(surface, f'{i:032x}') == []
        clock[0] = 1_000_000
        surface.tick()
        first = frames(surface)
        assert surface.state == 'ready'
        assert len(first) == 128
        assert first[0]['type'] == 'health'
        assert len(surface.pending_reads) == 1
        surface.tick()
        second = frames(surface)
        replies = [m['body'] for m in first + second if m['type'] == 'read_reply']
        assert len(replies) == 128 and len({m['correlation_id'] for m in replies}) == 128
        assert all(not m['ok'] and m['error']['code'] == 'deadline_exceeded' for m in replies)
        assert not surface.pending_reads and len(contexts) == 128
        assert surface.state == 'ready'
    finally:
        surface.close()


def test_tick_with_full_output_defers_expiry_and_health_without_dropping(tmp_path):
    surface, contexts, _, clock, _ = setup(tmp_path)
    try:
        assert read(surface) == []
        for _ in range(128):
            surface.health()
        clock[0] = 1_000_000
        surface.tick()
        assert surface.state == 'ready' and len(surface.pending_reads) == 1
        assert len(frames(surface)) == 128
        surface.tick()
        replies = [m for m in frames(surface) if m['type'] == 'read_reply']
        assert len(replies) == 1
        assert replies[0]['body']['error']['code'] == 'deadline_exceeded'
        assert not surface.complete_read(contexts[0], value=VALUE)
    finally:
        surface.close()


def test_snapshot_commit_delay_cannot_publish_after_deadline(tmp_path):
    surface, contexts, _, clock, _ = setup(tmp_path)
    try:
        assert read(surface) == []
        original_set = surface._set

        def delayed_set(key, value):
            original_set(key, value)
            if key == 'snapshot':
                clock[0] = 1_000_000

        surface._set = delayed_set
        assert surface.complete_read(contexts[0], value=VALUE)
        body = frames(surface)[0]['body']
        assert not body['ok'] and body['error']['code'] == 'deadline_exceeded'
        assert 'value' not in body
    finally:
        surface.close()

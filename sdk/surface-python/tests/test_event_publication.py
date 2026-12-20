"""Final enqueue authority, separate from transport-dequeue freshness."""
from itertools import chain, repeat

import pytest

from coglet_surface import Operation, Rejection, Surface
from coglet_surface.codec import decode_profile
from test_contract_profile import artifact, catalog, negotiate, surface
from test_surface import SURFACE, COGLET

EXPIRES = 5_000_000


def make_event(path, selected=False, create=True):
    if selected:
        a = artifact()
        a['entries']['softmax.app'] = ['softmax.private']
        a['operations']['softmax.app.state']['resources'] = ['softmax.private']
        s = surface(path, trusted=catalog(a), create=create)
        name = 'softmax.app.observation'
        payload = dict(operation='softmax.app.state', args={'id': 1}, value={'title': 'private'})
    else:
        binding = dict(entry='sensor.control', direction='event', input='sim:tick', output=None)
        schemas = {'sim::tick': dict(op='record', fields=[dict(name='value', optional=False,
                    type=dict(op='range', min=0, max=10))])}
        s = Surface(SURFACE, {COGLET}, path, create=create, clock=lambda: 0,
                    stop=lambda: None, extensions={'sensor.tick': binding}, schemas=schemas)
        s.register(Operation('sensor.tick', 'sensor.control', 'event', 'sim::tick', None,
                             ('softmax.private',), lambda a, c: None, lambda a, c: None))
        name, payload = 'sensor.tick', {'value': 1}
    # Reopen clock must retain the existing source epoch.
    s.clock = lambda: s.last_clock
    negotiate(s, '0.2' if selected else '0.1')
    s.grant([dict(coglet=COGLET, operations=list(s.operations),
                  resources=['softmax.private'], expires=max(EXPIRES, s.last_clock + 1000))])
    s.drain()
    return s, name, payload


@pytest.mark.parametrize('selected', [False, True])
@pytest.mark.parametrize('instant', [EXPIRES - 1, EXPIRES, EXPIRES + 1])
@pytest.mark.parametrize('stage', ['clock', 'validation', 'sequence', 'clock_save', 'encoding'])
def test_event_expiry_at_final_enqueue(tmp_path, monkeypatch, selected, instant, stage):
    s, name, payload = make_event(tmp_path/'s', selected)
    clock = [1000]
    s.clock = lambda: clock[0]
    if stage == 'clock':
        # No callback or concurrency: preflight succeeds, construction crosses expiry.
        samples = chain([EXPIRES - 1], repeat(instant))
        s.clock = lambda: next(samples)
    elif stage == 'validation':
        original = s._validate_operation
        def validate(*args):
            original(*args)
            clock[0] = instant
        monkeypatch.setattr(s, '_validate_operation', validate)
    elif stage in ('sequence', 'clock_save'):
        original = s._set
        def save(key, value):
            original(key, value)
            if ((stage == 'sequence' and key == 'seq') or
                    (stage == 'clock_save' and key == 'clock' and s._get('seq', -1) >= 0)):
                clock[0] = instant
        monkeypatch.setattr(s, '_set', save)
    else:
        original = s._message
        def encode(kind, body):
            raw = original(kind, body)
            if kind == 'event':
                clock[0] = instant
            return raw
        monkeypatch.setattr(s, '_message', encode)
    try:
        if instant < EXPIRES:
            s.event(COGLET, name, payload, epoch=s._get('epoch'))
            event = decode_profile(s.drain()[0])['body']
            assert event['payload'] == payload and event['seq'] == 0
            assert event['logical_time'] < EXPIRES
        else:
            with pytest.raises(Rejection) as refused:
                s.event(COGLET, name, payload, epoch=s._get('epoch'))
            assert refused.value.error['code'] == 'permission_denied'
            assert s.drain() == []
            assert s.state == 'ready'
    finally:
        s.close()


@pytest.mark.parametrize('selected,fence', [
    (selected, fence) for selected in (False, True)
    for fence in ('kill', 'revoke', 'epoch', 'owner', 'resource', 'operation', 'remove', 'disconnect')
] + [(True, 'read'), (True, 'read_resource')])
def test_event_rechecks_live_authority_after_encoding(tmp_path, monkeypatch, selected, fence):
    s, name, payload = make_event(tmp_path/'s', selected)
    epoch = s._get('epoch')
    original = s._message
    def encode(kind, body):
        raw = original(kind, body)
        if kind == 'event':
            if fence == 'kill':
                s.kill('operator')
            elif fence == 'revoke':
                s.grant([])
            elif fence == 'epoch':
                s._set('epoch', epoch + 1)
            elif fence == 'owner':
                s.grants[0]['coglet'] = 'coglet:' + 'c'*64
            elif fence == 'resource':
                s.grants[0]['resources'].clear()
            elif fence == 'operation':
                s.grants[0]['operations'].remove(name)
            elif fence == 'remove':
                s.remove(name)
            elif fence == 'disconnect':
                s.disconnect()
            elif fence == 'read':
                s.grants[0]['operations'].remove('softmax.app.state')
            else:
                s.grants[0]['resources'].clear()
        return raw
    monkeypatch.setattr(s, '_message', encode)
    try:
        with pytest.raises(Rejection):
            s.event(COGLET, name, payload, epoch=epoch)
        assert not any(decode_profile(r)['type'] == 'event' for r in s.drain())
    finally:
        s.close()


@pytest.mark.parametrize('selected', [False, True])
def test_refused_event_consumes_durable_sequence_without_reuse(tmp_path, selected):
    path = tmp_path/'s'
    s, name, payload = make_event(path, selected)
    s.event(COGLET, name, payload, epoch=s._get('epoch'))
    assert decode_profile(s.drain()[0])['body']['seq'] == 0
    samples = chain([EXPIRES - 1], repeat(EXPIRES))
    s.clock = lambda: next(samples)
    with pytest.raises(Rejection):
        s.event(COGLET, name, payload, epoch=s._get('epoch'))
    assert s.drain() == []
    assert s._get('seq') == 1  # A gap is allowed; reuse after restart is not.
    s.close()
    s, name, payload = make_event(path, selected, create=False)
    try:
        s.grant([dict(coglet=COGLET, operations=list(s.operations),
                      resources=['softmax.private'], expires=EXPIRES + 1000)])
        s.drain()
        s.event(COGLET, name, payload, epoch=s._get('epoch'))
        assert decode_profile(s.drain()[0])['body']['seq'] == 2
    finally:
        s.close()

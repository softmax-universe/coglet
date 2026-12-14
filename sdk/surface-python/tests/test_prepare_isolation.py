"""Prepare may inspect/refuse, but cannot rewrite validated execution inputs."""
from copy import deepcopy
from dataclasses import replace

import pytest

from coglet_surface import DEFERRED_READ, Rejection
from coglet_surface.codec import decode_profile
from test_contract_profile import artifact, catalog, grant, negotiate, request, surface
from test_surface import CID, COGLET, act, make_surface


def test_prepare_cannot_rewrite_validated_expression(tmp_path):
    s, _ = make_surface(tmp_path)
    prepared, executed = [], []

    def prepare(args, context):
        prepared.append(args)
        args['intensity'] = 1001  # Outside the validated schema's maximum.

    op = s.operations['expression.set_expression']
    s.operations[op.name] = replace(op, prepare=prepare,
        execute=lambda args, context: executed.append(args) or {})
    try:
        first = act(s)
        assert first[0]['body']['accepted'] is True
        assert first[1]['body']['payload']['status'] == 'succeeded'
        raw = s.db.execute('SELECT envelope FROM actions').fetchone()[0]
        original = decode_profile(raw)['body']['action']['args']
        assert executed == [original]
        assert original['intensity'] == 500
        assert prepared[0]['intensity'] == 1001
        retry = act(s)
        assert retry[0] == first[0]
        assert retry[1]['body']['payload'] == first[1]['body']['payload']
        assert len(prepared) == len(executed) == 1
    finally:
        s.close()


@pytest.mark.parametrize('kind', ['act', 'read'])
@pytest.mark.parametrize('nested', [False, True])
def test_prepare_detaches_scalar_and_nested_inputs(tmp_path, kind, nested):
    a = artifact()
    scalar = dict(op='range', min=0, max=10)
    a['rules']['query'] = dict(op='record', fields=[dict(name='id', optional=False,
        type=(dict(op='array', min=1, max=2, item=dict(op='record', fields=[
            dict(name='value', optional=False, type=scalar)])) if nested else scalar))])
    a['operations']['softmax.app.rename']['input'] = next(
        uri for uri, rule in a['schemas'].items() if rule == 'query')
    s = surface(tmp_path / 'state.db', trusted=catalog(a))
    capability = 'softmax.app.rename' if kind == 'act' else 'softmax.app.state'
    original = {'id': [{'value': 5}]} if nested else {'id': 5}
    prepared, executed, contexts = [], [], []

    def prepare(args, context):
        prepared.append(args)
        if nested:
            args['id'][0]['value'] = 1001
            args['id'].append({'value': 1001})
        else:
            args['id'] = 1001

    def execute(args, context):
        executed.append(deepcopy(args))
        contexts.append(context)
        return {} if kind == 'act' else DEFERRED_READ

    op = s.operations[capability]
    s.operations[capability] = replace(op, prepare=prepare, execute=execute)
    try:
        negotiate(s)
        grant(s)
        raw, replies = request(s, kind, capability, original)
        assert executed == [original]
        assert prepared[0] != original
        if kind == 'act':
            assert replies[0]['body']['accepted'] is True
            assert replies[1]['body']['payload']['status'] == 'succeeded'
            saved = s.db.execute('SELECT envelope FROM actions').fetchone()[0]
            assert saved == raw
            assert decode_profile(saved)['body']['action']['args'] == original
            _, retry = request(s, kind, capability, original)
            assert retry[0] == replies[0]
            assert retry[1]['body']['payload'] == replies[1]['body']['payload']
            assert len(prepared) == len(executed) == 1
        else:
            assert replies == []
            saved = s.pending_reads[CID][0]
            assert saved == decode_profile(raw)['body']
            assert saved['args'] == original
            assert s.complete_read(contexts[0], value={'title': 'hello'})
            reply = decode_profile(s.drain()[0])
            assert reply['body']['ok'] is True
            assert executed == [original]
            assert len(prepared) == 2  # Completion still rechecks prepare.
            assert saved['args'] == original
    finally:
        s.close()


@pytest.mark.parametrize('kind', ['act', 'read'])
def test_mutating_prepare_refusal_never_executes(tmp_path, kind):
    s = surface(tmp_path / 'state.db', trusted=catalog())
    capability = 'softmax.app.rename' if kind == 'act' else 'softmax.app.state'
    original = {'title': 'original'} if kind == 'act' else {'id': 5}
    prepared, executed = [], []

    def prepare(args, context):
        prepared.append(args)
        args.clear()
        raise Rejection('unavailable')

    op = s.operations[capability]
    s.operations[capability] = replace(op, prepare=prepare,
        execute=lambda args, context: executed.append(args))
    try:
        negotiate(s)
        grant(s)
        raw, replies = request(s, kind, capability, original)
        reply = replies[0]['body']
        assert reply['error']['code'] == 'unavailable'
        assert not reply['accepted' if kind == 'act' else 'ok']
        assert executed == []
        if kind == 'act':
            saved = s.db.execute('SELECT envelope FROM actions WHERE coglet=? AND id=?',
                                 (COGLET, CID)).fetchone()[0]
            assert saved == raw
            _, retry = request(s, kind, capability, original)
            assert retry == replies
            assert len(prepared) == 1
    finally:
        s.close()

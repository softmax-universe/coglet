"""Go/Node trial cases rewritten against the opt-in Python API."""
from copy import deepcopy
import importlib.util
import json
from pathlib import Path
import subprocess
import sys

import pytest

from coglet_surface.skill_capsule import SkillCapsule, compile_skill_capsule

_EXAMPLE = Path(__file__).parents[1] / 'examples' / 'skill_capsule.py'
_spec = importlib.util.spec_from_file_location('capsule_example', _EXAMPLE)
_example = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_example)
recording = _example.recording
encode = _example.encode
INITIAL = {'available': 'birch', 'selected': None, 'staged': None, 'ready': True}
PARAMS = b'{"item":"birch"}'


def compile_changed(change):
    t = recording()
    change(t)
    return compile_skill_capsule(encode(t))


def region(t, n=0):
    return t['steps'][n]['region']


def test_deterministic_replay():
    archive = encode(recording())
    capsule = compile_skill_capsule(archive)
    assert isinstance(capsule, SkillCapsule)
    assert capsule.trace_digest == 'sha256:c38314738ccd3fb4fce7118635a26a4a786b68621e77afbe9d2433eaf312800a'
    state = encode(INITIAL)
    first = capsule.replay(PARAMS, state)
    assert first.status == 'completed' and first.residual is None
    assert [a.op for a in first.actions] == ['inventory.select', 'inventory.stage']
    assert [a.args for a in first.actions] == [{'item': 'birch'}] * 2
    assert first.state == dict(INITIAL, selected='birch', staged='birch')
    assert first.state_hash == 'sha256:7c60eedb7e413e21207aad8b592c982ce7341366bb778340b6d38bd18e954bec'
    assert all(capsule.replay(PARAMS, state) == first for _ in range(20))
    first.state['selected'] = 'mutation'
    first.actions[0].args['item'] = 'mutation'
    again = capsule.replay(PARAMS, state)
    assert again.state['selected'] == again.actions[0].args['item'] == 'birch'
    assert state == encode(INITIAL) and archive == encode(recording())
    run = subprocess.run([sys.executable, str(_EXAMPLE)], text=True, capture_output=True, check=True)
    assert run.stdout == 'completed birch 2\nresidual precondition 0\n'


def test_guard_trip_preserves_entry():
    capsule = compile_skill_capsule(encode(recording()))
    entry = dict(INITIAL, ready=False)
    result = capsule.replay(PARAMS, encode(entry))
    assert result.status == 'residual' and result.state == entry and result.actions == ()
    residual = result.residual
    assert residual.region == 0 and residual.reason == 'precondition'
    assert residual.op == 'llm.complete'
    assert residual.source_skill == recording()['sourceSkill']
    assert residual.instructions == recording()['residual']['instructions']
    assert residual.params == {'item': 'birch'} and residual.state == entry
    # A postguard that holds for the recording but not new parameters must roll
    # back only the second region, preserving the successful first region.
    capsule = compile_changed(lambda t: region(t, 1)['post'][0].update(equals={'literal': 'oak'}))
    result = capsule.replay(PARAMS, encode(INITIAL))
    assert result.status == 'residual' and len(result.actions) == 1
    assert result.residual.reason == 'postcondition' and result.residual.region == 1
    assert result.state == dict(INITIAL, selected='birch')
    result.residual.state['selected'] = 'mutation'
    result.residual.params['item'] = 'mutation'
    assert result.state['selected'] == result.actions[0].args['item'] == 'birch'


@pytest.mark.parametrize('change', [
    lambda t: t.update(steps=[]),
    lambda t: t.update(steps=t['steps'][:1]),
    lambda t: t['steps'][0]['recorded'].pop('after'),
    lambda t: t['steps'][0]['recorded'].update(args=None),
    lambda t: t['steps'][0]['recorded'].update(after={}),
    lambda t: t['steps'][0]['recorded'].update(before=[]),
    lambda t: t['steps'][1]['recorded']['before'].update(ready=False),
    lambda t: region(t).update(pre=[]),
    lambda t: region(t).update(args={'js': 'process.exit()'}),
    lambda t: region(t).update(args={'param': 'item', 'literal': 0}),
    lambda t: region(t)['writes'][0].update(extra=0),
    lambda t: region(t)['pre'][0].update(extra=0),
    lambda t: t['steps'][0].update(extra=0),
    lambda t: t['steps'][0]['recorded'].update(extra=0),
    lambda t: region(t).update(extra=0),
    lambda t: t.update(code='eval'),
    lambda t: t['residual'].update(instructions='  '),
    lambda t: t['residual'].update(op='manage.patch'),
    lambda t: t['residual'].update(extra=0),
    lambda t: t.update(parameters={}, bindings={}),
    lambda t: (t['parameters'].update(extra='string'), t['bindings'].update(extra='x')),
    lambda t: t.update(sourceSkill='sha256:bad'),
    lambda t: t.update(sourceSkill='sha256:' + 'A' * 64),
    lambda t: t['bindings'].update(item=42),
    lambda t: region(t).update(args={'param': 'absent'}),
])
def test_ungrounded_trace_refuses(change):
    with pytest.raises(ValueError):
        compile_changed(change)


@pytest.mark.parametrize('op', ['manage.patch', 'factory.request', 'llm.complete', 'fs', 'inventory.bad-op'])
def test_forbidden_operation(op):
    with pytest.raises(ValueError):
        compile_changed(lambda t: region(t).update(op=op))


@pytest.mark.parametrize('name', ['__proto__', 'constructor', 'prototype', '1bad', 'a' * 65, 'é'])
def test_path_names(name):
    with pytest.raises(ValueError):
        compile_changed(lambda t: region(t)['writes'][0].update(path=[name]))


@pytest.mark.parametrize('raw', [
    b'{"item":"birch","\\u0069tem":"birch"}', b'{"item":"\\ud800"}',
    b'{"item":"\\udc00"}', b'{"item":"\xff"}', b'{"item":NaN}',
    b'{"item":Infinity}', b'{"item":1e999}', b'{}{}', b'null', b'[]',
    b'{"item":"oak","extra":"x"}', b'{"item":1}', b'{}',
])
def test_strict_replay_json(raw):
    capsule = compile_skill_capsule(encode(recording()))
    with pytest.raises(ValueError):
        capsule.replay(raw, encode(INITIAL))
    if raw not in (b'{"item":"oak","extra":"x"}', b'{"item":1}', b'{}'):
        with pytest.raises(ValueError):
            capsule.replay(PARAMS, raw)


def test_strict_compile_json():
    raw = encode(recording())
    invalid = [raw + b'{}', raw.replace(b'"item": "string"', b'"item":"string","\\u0069tem":"string"'),
               raw.replace(b'oak', b'\\ud800', 1), raw.replace(b'oak', b'\xff', 1),
               raw.replace(b'oak', b'\\udc00', 1)]
    for data in invalid:
        with pytest.raises(ValueError):
            compile_skill_capsule(data)
    for data in [None, recording(), raw.decode(), bytearray(raw)]:
        with pytest.raises(ValueError):
            compile_skill_capsule(data)


def expression(depth):
    e = {'param': 'item'}
    for _ in range(depth):
        e = {'record': {'a': e}}
    return e


def test_capsule_limits():
    capsule = compile_skill_capsule(encode(recording()))
    for state in [b' ' * 65537, b'null', b'[]', b'[' * 130 + b']' * 130,
                  b'{"v":[' + b'1e20,' * 8400 + b'0]}']:
        with pytest.raises(ValueError):
            capsule.replay(PARAMS, state)
    changes = [
        lambda t: t.update(steps=t['steps'] + [t['steps'][1]] * 63),
        lambda t: region(t).update(pre=region(t)['pre'][:1] * 33),
        lambda t: region(t).update(post=region(t)['post'] * 33),
        lambda t: region(t).update(writes=region(t)['writes'] * 33),
        lambda t: region(t)['writes'][0].update(path=['a'] * 17),
        lambda t: region(t).update(args=expression(17)),
        lambda t: t['residual'].update(instructions='a' * 4001),
        lambda t: t['residual'].update(instructions='😀' * 2001),
        lambda t: t['steps'][0]['recorded'].update(args='a' * 65536),
        lambda t: t.update(parameters={f'slot{i}': 'string' for i in range(33)},
                           bindings={f'slot{i}': 'x' for i in range(33)}),
    ]
    for change in changes:
        with pytest.raises(ValueError):
            compile_changed(change)
    raw = encode(recording())
    compile_skill_capsule(raw + b' ' * (65536 - len(raw)))
    with pytest.raises(ValueError):
        compile_skill_capsule(raw + b' ' * (65537 - len(raw)))
    compile_changed(lambda t: t['residual'].update(instructions='😀' * 2000))
    compile_changed(lambda t: region(t).update(pre=region(t)['pre'][:1] * 32))
    compile_changed(lambda t: region(t).update(post=region(t)['post'] * 32))
    compile_changed(lambda t: region(t).update(writes=region(t)['writes'] * 32))
    # No-op repeats maintain a continuous recording at the exact region bound.
    t = recording()
    last = deepcopy(t['steps'][1])
    last['recorded']['before'] = deepcopy(last['recorded']['after'])
    t['steps'] += [last] * 62
    compile_skill_capsule(encode(t))


def test_parallel_assignment_and_missing_write_parent():
    capsule = compile_changed(lambda t: region(t)['writes'].append(
        {'path': ['staged'], 'value': {'state': ['selected']}}))
    assert capsule.replay(PARAMS, encode(INITIAL)).status == 'completed'
    # Archive provides a nested write parent; runtime can omit it. A partial
    # staged write must never escape when the next write cannot find its parent.
    t = recording()
    for s in t['steps']:
        for field in ('before', 'after'):
            s['recorded'][field]['nested'] = {'value': 'oak'}
    region(t)['writes'].append({'path': ['nested', 'value'], 'value': {'param': 'item'}})
    # Keep the later entry continuous with the successful first snapshot.
    c = compile_skill_capsule(encode(t))
    r = c.replay(PARAMS, encode(INITIAL))
    assert r.residual.reason == 'state binding' and r.actions == () and r.state == INITIAL


def test_expanded_arguments_atomic():
    t = recording()
    r = {'op': 'offline.copy',
         'args': {'record': {'first': {'param': 'item'}, 'second': {'param': 'item'}}},
         'pre': [{'path': ['ready'], 'equals': {'literal': True}}],
         'post': [{'path': ['ready'], 'equals': {'literal': True}}],
         'writes': [{'path': ['value'], 'value': {'param': 'item'}}]}
    after = {'ready': True, 'value': 'oak'}
    t['steps'] = [
        {'region': r, 'recorded': {'args': {'first': 'oak', 'second': 'oak'},
                                  'before': {'ready': True}, 'after': after}},
        {'region': r, 'recorded': {'args': {'first': 'oak', 'second': 'oak'},
                                  'before': after, 'after': after}},
    ]
    c = compile_skill_capsule(encode(t))
    for size in (32750, 35000):
        value = 'v' * size
        entry = {'ready': True}
        result = c.replay(encode({'item': value}), encode(entry))
        if size == 32750:
            assert result.status == 'completed' and len(result.actions) == 2
        else:
            assert result.residual.reason == 'state binding'
            assert not result.actions and result.state == entry


@pytest.mark.parametrize('state,expected', [
    (b'{"v":7,"note":"\\\\u2028"}', 'sha256:f55c6abf39cae2bd4bca1d8b7c24be45ffd68211c317629fb757f65d0587e17b'),
    (b'{"v":7,"note":"\\\\u2029"}', 'sha256:71e6fd2c2eb77f2249328ea72a4a9b7e6a7f9b43a672712d00bac53af6e16d29'),
])
def test_canonical_string_hashes(state, expected):
    r = compile_skill_capsule(encode(recording())).replay(PARAMS, state)
    assert r.state_hash == expected


def test_postguard_state_expressions_use_staged_snapshot():
    # Go/Node postconditions evaluate both sides against the proposed snapshot.
    t = recording()
    region(t)['post'][0]['equals'] = {'state': ['selected']}
    c = compile_skill_capsule(encode(t))
    result = c.replay(PARAMS, encode(INITIAL))
    assert result.status == 'completed' and result.state['selected'] == 'birch'
    # A postguard expecting the old value after it was overwritten is ungrounded.
    t = recording()
    region(t)['post'][0]['equals'] = {'literal': None}
    with pytest.raises(ValueError):
        compile_skill_capsule(encode(t))


def test_numeric_types_do_not_alias_booleans():
    t = recording()
    region(t)['pre'][1]['equals'] = {'literal': 1}
    with pytest.raises(ValueError):
        compile_skill_capsule(encode(t))

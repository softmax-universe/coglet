"""Real module subprocesses, offline inputs and exact gateway-byte assertions."""
from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

import pytest

from coglet_surface.planning_prompt import PromptTail, StablePrompt
from coglet_surface.projected_planning import assemble
from coglet_surface.tool_deferral import GrantedCatalog, History, Invocation, Request, Tool

ROOT = Path(__file__).resolve().parents[1]


@pytest.fixture
def inputs(tmp_path):
    template = dict(identity='planner 雪', instructions='Choose names, not authority.',
                    kit=['observe', 'request_schema'], reply_schema={'type': 'object'})
    tail = dict(observations={'seen': ['雪']}, events=[], goals=['plan'], program=None)
    schemas = [' { "z": "雪", "type" : "object" }\n', ' { } ', '{"pinned":true}']
    tools = [Tool(name, raw.encode(), hashlib.sha256(raw.encode()).hexdigest(), eligible)
             for name, raw, eligible in zip(['used', 'unused', 'required'], schemas,
                                             [True, True, False])]
    catalog = GrantedCatalog.from_tools('explicit-granted', 7, tools)
    identity = vars(catalog.identity)
    config = dict(catalog=dict(identity=identity, tools=[
        dict(tool_id=t.tool_id, schema=t.schema.decode(), schema_sha256=t.schema_sha256,
             eligible=t.eligible) for t in tools]), logical_time=10, previous_logical_time=9,
        history=dict(identity=identity, start=0, through=10, complete=True,
                     invocations=[dict(tool_id='used', logical_time=2)]),
        request=dict(identity=identity, tool_ids=[]))
    for name, value in [('template', template), ('tail', tail), ('config', config)]:
        (tmp_path / name).write_text(json.dumps(value, ensure_ascii=False), encoding='utf-8')
    return tmp_path, template, tail, config, catalog


def run(inputs, config=False, extra=(), env=None):
    path = inputs[0]
    command = [sys.executable, '-m', 'coglet_surface.plan_cli',
               '--template', str(path / 'template'), '--tail', str(path / 'tail')]
    if config:
        command += ['--catalog-config', str(path / 'config')]
    return subprocess.run(command + list(extra), cwd=ROOT, capture_output=True,
                          timeout=10, env=env)


def update(inputs, name, value):
    (inputs[0] / name).write_text(json.dumps(value, ensure_ascii=False), encoding='utf-8')


def success(result):
    assert result.returncode == 0, result.stderr
    assert result.stderr == b''
    value = json.loads(result.stdout)
    assert set(value) == {'system', 'user'}
    assert all(type(v) is str for v in value.values())
    return value


def rows(result):
    return json.loads(json.loads(success(result)['user'])['observations']['tool_catalog'])


def refused(result):
    assert result.returncode == 2
    assert result.stdout == b''
    assert result.stderr in (b'plan_cli: input refused\n', b'plan_cli: invalid arguments\n')


def test_cli_compiles_exact_gateway_input(inputs):
    _, template, tail, _, catalog = inputs
    stable, volatile = StablePrompt(**template), PromptTail(**tail)
    assert success(run(inputs)) == stable.build(volatile)
    expected = assemble(stable, volatile, catalog,
                        History(catalog.identity, 0, 10, True, (Invocation('used', 2),)),
                        Request(catalog.identity), logical_time=10, previous_logical_time=9)
    result = run(inputs, True)
    assert success(result) == expected.gateway_input
    assert result.stdout == (json.dumps(expected.gateway_input, ensure_ascii=False,
                                       separators=(',', ':')) + '\n').encode()


def test_cli_catalog_defers_only_complete_unused_history(inputs):
    catalog = inputs[4]
    assert rows(run(inputs, True)) == [
        dict(name='used', schema=catalog.tools[0].schema.decode()), dict(name='unused'),
        dict(name='required', schema=catalog.tools[2].schema.decode())]


def test_cli_expands_only_pinned_granted_schema(inputs):
    config, catalog = inputs[3:]
    config['request']['tool_ids'] = ['unused']
    update(inputs, 'config', config)
    tail = inputs[2]
    tail['observations'] = {'name': 'unused', 'schema': 'model replacement is not a source'}
    update(inputs, 'tail', tail)
    assert rows(run(inputs, True))[1]['schema'].encode() == catalog.tools[1].schema
    for name in ['not-granted', 'used']:
        bad = deepcopy(config)
        bad['request']['tool_ids'] = [name, name]
        update(inputs, 'config', bad)
        refused(run(inputs, True))
    for field in ['request', 'history']:
        bad = deepcopy(config)
        bad[field]['identity']['revision'] = 8
        update(inputs, 'config', bad)
        refused(run(inputs, True))
    bad = deepcopy(config)
    bad['catalog']['tools'][1]['schema'] += 'tampered'
    update(inputs, 'config', bad)
    refused(run(inputs, True))


@pytest.mark.parametrize('missing', [None, 'identity', 'start', 'through', 'complete', 'invocations',
                                    'entire-history'])
def test_cli_incomplete_history_keeps_full_schema(inputs, missing):
    config, catalog = inputs[3:]
    if missing == 'entire-history':
        del config['history']
    elif missing is None:
        config['history']['complete'] = False
    else:
        del config['history'][missing]
    update(inputs, 'config', config)
    assert [row['schema'].encode() for row in rows(run(inputs, True))] == [
        tool.schema for tool in catalog.tools]


@pytest.mark.parametrize('case', [
    'duplicate', 'nested-duplicate', 'unknown-template', 'unknown-tail', 'unknown-config',
    'unknown-tool', 'unknown-history', 'unknown-request', 'unknown-limit', 'bad-pin',
    'bad-catalog-pin', 'revision', 'time-bool', 'time-float', 'time-negative', 'time-huge',
    'regression', 'window', 'invocation-time', 'invocation-order', 'invocation-unknown',
    'history-bool', 'limit-bool', 'limit-zero', 'limit-huge', 'output-bound', 'input-bound',
    'nan', 'infinity', 'float', 'surrogate', 'integer-overflow', 'invalid-json', 'utf8',
    'oversize', 'directory', 'fifo', 'missing', 'null', 'schema-type', 'kit-type',
])
def test_cli_refusal_emits_no_partial_output(inputs, case):
    path, template, tail, config, _ = inputs
    if case == 'duplicate':
        (path / 'template').write_text('{"identity":"PRIVATE_SENTINEL","identity":"x"}')
    elif case == 'nested-duplicate':
        (path / 'tail').write_text('{"observations":{"PRIVATE_SENTINEL":1,"PRIVATE_SENTINEL":2}}')
    elif case.startswith('unknown-'):
        target = {'template': template, 'tail': tail, 'config': config,
                  'tool': config['catalog']['tools'][0], 'history': config['history'],
                  'request': config['request'], 'limit': config.setdefault('limits', {})}[case[8:]]
        target['PRIVATE_SENTINEL'] = 'secret'
        for name, value in [('template', template), ('tail', tail), ('config', config)]:
            update(inputs, name, value)
    elif case in ('nan', 'infinity', 'float', 'integer-overflow'):
        raw = {'nan': 'NaN', 'infinity': '1e9999', 'float': '0.5',
               'integer-overflow': str(2**63)}[case]
        (path / 'tail').write_text('{"observations":' + raw + ',"events":[],"goals":[],"program":null}')
    elif case == 'surrogate':
        tail['observations'] = '\ud800'
        (path / 'tail').write_text(json.dumps(tail))
    elif case in ('invalid-json', 'utf8', 'oversize'):
        (path / 'config').write_bytes({'invalid-json': b'{PRIVATE_SENTINEL', 'utf8': b'\xff',
                                       'oversize': b' ' * (4194304 + 1)}[case])
    elif case in ('directory', 'fifo', 'missing'):
        (path / 'config').unlink()
        if case == 'directory':
            (path / 'config').mkdir()
        elif case == 'fifo':
            os.mkfifo(path / 'config')
    elif case == 'null':
        update(inputs, 'config', None)
    elif case == 'kit-type':
        template['kit'] = 'observe'
        update(inputs, 'template', template)
    else:
        if case == 'bad-pin':
            config['catalog']['tools'][0]['schema_sha256'] = '0' * 64
        elif case == 'bad-catalog-pin':
            config['catalog']['identity']['sha256'] = '0' * 64
        elif case == 'revision':
            config['catalog']['identity']['revision'] = True
        elif case.startswith('time-'):
            config['logical_time'] = {'time-bool': True, 'time-float': 1.0,
                                      'time-negative': -1, 'time-huge': 2**64}[case]
        elif case == 'regression':
            config['previous_logical_time'] = 11
        elif case == 'window':
            config['history']['through'] = 9
        elif case == 'invocation-time':
            config['history']['invocations'][0]['logical_time'] = -1
        elif case == 'invocation-order':
            config['history']['invocations'] += [dict(tool_id='used', logical_time=1)]
        elif case == 'invocation-unknown':
            config['history']['invocations'][0]['tool_id'] = 'not-granted'
        elif case == 'history-bool':
            config['history']['complete'] = 1
        elif case.startswith('limit-'):
            config['limits'] = {'max_tools': {'limit-bool': True, 'limit-zero': 0,
                                             'limit-huge': 16777217}[case]}
        elif case == 'output-bound':
            config['limits'] = {'max_output_bytes': 1}
        elif case == 'input-bound':
            config['max_input_bytes'] = 1
        elif case == 'schema-type':
            config['catalog']['tools'][0]['schema'] = {'type': 'object'}
        else:
            raise AssertionError(case)
        update(inputs, 'config', config)
    refused(run(inputs, True))


def test_cli_does_not_modify_inputs(inputs):
    path = inputs[0]
    before = {p.name: p.read_bytes() for p in path.iterdir()}
    for p in path.iterdir():
        p.chmod(0o444)
    success(run(inputs, True))
    refused(run(inputs, True, ['--unknown-PRIVATE_SENTINEL']))
    assert {p.name: p.read_bytes() for p in path.iterdir()} == before


def test_cli_standing_prefix_is_stable(inputs):
    initial = success(run(inputs))['system'].encode()
    with_catalog = success(run(inputs, True))['system'].encode()
    inputs[2]['events'] = ['new event']
    update(inputs, 'tail', inputs[2])
    inputs[3]['history']['invocations'] = [dict(tool_id='unused', logical_time=3)]
    update(inputs, 'config', inputs[3])
    assert success(run(inputs, True))['system'].encode() == initial == with_catalog
    # Ambient configuration files and environment values do not select a catalog.
    (inputs[0] / 'ambient.json').write_text('PRIVATE_SENTINEL')
    env = dict(os.environ, COGLET_CATALOG_CONFIG=str(inputs[0] / 'ambient.json'))
    assert 'tool_catalog' not in json.loads(success(run(inputs, env=env))['user'])['observations']


def test_cli_exact_input_bound_and_first_logical_time(inputs):
    config = inputs[3]
    config['logical_time'] = 0
    config['previous_logical_time'] = None
    config.pop('history')
    update(inputs, 'config', config)
    expected = success(run(inputs, True))
    config['max_input_bytes'] = sum(len(v.encode()) for v in expected.values())
    update(inputs, 'config', config)
    assert success(run(inputs, True)) == expected
    config['max_input_bytes'] -= 1
    update(inputs, 'config', config)
    refused(run(inputs, True))

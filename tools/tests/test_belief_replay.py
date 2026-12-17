"""Black-box executable acceptance; no replacement ledger implementation."""
import copy
import json
import os
from pathlib import Path
import subprocess
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]
CLI = ROOT / 'tools/belief_replay.py'
EMPTY = {'version': 1, 'batches': []}


def observation(id='a', value='red', **kw):
    return dict(id=id, entity='lamp:1', predicate='color', value=value,
                source='caller:one', observed_at=1, verified=None, **kw)


def batch(observations=(), edges=(), cash_out=()):
    return dict(observations=list(observations), edges=list(edges), cash_out=list(cash_out))


def append(b):
    return dict(op='append', batch=b)


def edge(a, b, relation='Supersedes'):
    return dict(from_=a, to=b, relation=relation, effective_at=2) | {'from': a}


def retirement(a, b, relation='Supersedes'):
    e = edge(a, b, relation)
    del e['from_']
    return e


def request(ops=(), initial=None):
    return dict(version=1, initial=EMPTY if initial is None else initial, operations=list(ops))


def run(raw, *args):
    data = json.dumps(raw).encode() if not isinstance(raw, bytes) else raw
    env = os.environ.copy()
    env['PYTHONPATH'] = str(ROOT / 'sdk/surface-python')
    return subprocess.run([sys.executable, str(CLI), '-', *map(str, args)], input=data,
                          capture_output=True, env=env, cwd=ROOT, timeout=20)


def success(doc, *args):
    p = run(doc, *args)
    assert p.returncode == 0, p.stderr
    assert p.stderr == b''
    return json.loads(p.stdout)


def refused(raw, tmp_path):
    output = tmp_path / 'must-not-exist.json'
    p = run(raw, '--output', output)
    assert p.returncode == 2
    assert p.stdout == b''
    assert p.stderr == b'belief-replay: request refused\n'
    assert not output.exists()
    p = run(raw)
    assert (p.returncode, p.stdout, p.stderr) == (
        2, b'', b'belief-replay: request refused\n')


def test_conflict_abstain_supersession_repeat():
    ops = [append(batch([observation()])),
           append(batch([observation('b', 'blue')])),
           dict(op='resolve', entity='lamp:1', predicate='color', at=2),
           dict(op='diagnostic', at=2),
           append(batch(edges=[retirement('b', 'a')])),
           dict(op='resolve', entity='lamp:1', predicate='color', at=2),
           dict(op='diagnostic', at=2)]
    doc = request(ops)
    first, second = run(doc), run(doc)
    assert first.returncode == second.returncode == 0
    assert first.stdout == second.stdout and first.stderr == second.stderr == b''
    report = json.loads(first.stdout)
    rows = report['operations']
    assert rows[2]['resolution'] == dict(abstain='Conflict', candidates=['a', 'b'], observations=[])
    assert rows[3]['density'] == dict(active=2, conflicting=2)
    assert rows[5]['resolution']['observations'] == [observation('b', 'blue')]
    assert rows[5]['resolution']['abstain'] is None
    assert rows[6]['density'] == dict(active=1, conflicting=0)
    assert len(report['final']['batches']) == 3
    assert report['final']['batches'][0]['observations'] == [observation()]
    for previous, row in zip([report['initial']] + [r['after'] for r in rows], rows):
        assert row['before'] == previous
    for i in (2, 3, 5, 6):
        assert rows[i]['before'] == rows[i]['after']


def test_abstentions_time_and_empty_density():
    rows = success(request([
        dict(op='diagnostic', at=0),
        dict(op='resolve', entity=None, predicate='p', at=0),
        dict(op='resolve', entity='', predicate='p', at=0),
        dict(op='resolve', entity='unknown', predicate='p', at=(1 << 64) - 1),
    ]))['operations']
    assert rows[0]['density'] == dict(active=0, conflicting=0)
    assert [r['resolution']['abstain'] for r in rows[1:]] == [
        'IdentityRequired', 'IdentityRequired', 'NoEvidence']


def test_each_rejected_transaction_preserves_exact_history():
    a = observation()
    a['verified'] = dict(check='literal-check', expected='pass')
    initial = success(request([append(batch([a], cash_out=[
        dict(claim='a', check='literal-check', result='pass')]))]))['final']
    good = dict(claim='a', check='literal-check', result='pass')
    ops = [
        (batch([observation('b')]), 'CashOutRequired'),
        (batch([observation('b')], cash_out=[good | {'result': 'FAIL-private'}]), 'CashOutFailed'),
        (batch(edges=[retirement('missing', 'a')]), 'MissingEndpoint'),
        (batch([observation('b')], [retirement('b', 'a'), retirement('a', 'b')]), 'Cycle'),
        (batch([observation()], cash_out=[good]), 'Duplicate'),
        (batch(), 'Invalid'),
        (batch([observation('b')], cash_out=[good, good]), 'Duplicate'),
    ]
    rows = success(request([append(b) for b, _ in ops], initial))['operations']
    for row, (_, error) in zip(rows, ops):
        assert row['accepted'] is False and row['error'] == error
        assert row['before'] == row['after'] == initial
        assert json.dumps(row['before'], separators=(',', ':')) == json.dumps(row['after'], separators=(',', ':'))
    # Matching caller strings are evidence only, not executable code.
    c = observation('code')
    c['verified'] = dict(check='__import__("os").abort()', expected='not truth')
    report = success(request([append(batch([c], cash_out=[dict(
        claim='code', check=c['verified']['check'], result='not truth')]))]))
    assert report['operations'][0]['accepted']


@pytest.mark.parametrize('raw', [
    b'', b'{} trailing', b'\xff', b'{}\x00', b'{"version":1,"version":1}',
    b'{"version":NaN}', b'{"version":Infinity}', b'[]', b'null',
    b'[' * 2000 + b']' * 2000,
    json.dumps(request()).encode() + b'{}',
    json.dumps(request()).replace('"operations": []', '"operations": [], "secret": "LEAK"').encode(),
])
def test_bad_encoding_and_json(raw, tmp_path):
    refused(raw, tmp_path)


@pytest.mark.parametrize('mutation', [
    lambda d: d.update(version=True),
    lambda d: d.update(operations=[dict(op='unknown')]),
    lambda d: d.update(operations=[dict(op='diagnostic', at=True)]),
    lambda d: d.update(operations=[dict(op='diagnostic', at=-1)]),
    lambda d: d.update(operations=[dict(op='diagnostic', at=1 << 64)]),
    lambda d: d.update(operations=[dict(op='diagnostic', at=1e300)]),
    lambda d: d.update(operations=[dict(op='diagnostic', at=0, extra=1)]),
    lambda d: d.update(operations=[dict(op='diagnostic', at=0)] * 33),
    lambda d: d.update(operations=[append(batch([observation(value='x' * 4097)]))]),
    lambda d: d.update(operations=[append(batch([observation('x' * 129)]))]),
    lambda d: d.update(operations=[append(batch([observation(value='\ud800')]))]),
    lambda d: d.update(operations=[append(batch([observation()] * 257))]),
    lambda d: d.update(operations=[append(batch(edges=[retirement('a', 'b')] * 513))]),
    lambda d: d.update(operations=[append(batch(cash_out=[{}] * 4097))]),
    lambda d: d.update(initial={'version': 1, 'batches': [], 'extra': 1}),
    lambda d: d.update(initial={'version': 1, 'batches': [batch([observation(), observation()])]}),
])
def test_schema_refusal(mutation, tmp_path):
    doc = request()
    mutation(doc)
    refused(doc, tmp_path)


def test_validate_late_operation_before_any_publication(tmp_path):
    refused(request([append(batch([observation()])), dict(op='diagnostic', at='private')]), tmp_path)
    raw = json.dumps(request([append(batch([observation()]))])).replace(
        '"id": "a"', '"id": "a", "id": "b"').encode()
    refused(raw, tmp_path)


def test_bounds_and_new_output_only(tmp_path):
    # Inclusive input limit, and limit+1 refusal, before decoding.
    raw = json.dumps(request()).encode()
    success(raw + b' ' * ((2 << 20) - len(raw)))
    refused(raw + b' ' * ((2 << 20) + 1 - len(raw)), tmp_path)
    observations = [observation(str(i), 'v' * 4096) for i in range(256)]
    # Cumulative snapshot byte limit is SDK-owned; refusal preserves empty state.
    row = success(request([append(batch(observations))]))['operations'][0]
    assert row['error'] == 'Limit' and row['before'] == row['after'] == EMPTY
    boundary = observation('i' * 128, 'é' * 2048)
    assert success(request([append(batch([boundary]))]))['operations'][0]['accepted']
    ops = [dict(op='diagnostic', at=0)] * 32
    assert len(success(request(ops))['operations']) == 32
    out = tmp_path / 'report.json'
    p = run(request(), '--output', out)
    assert p.returncode == 0 and p.stdout == p.stderr == b''
    saved = out.read_bytes()
    assert json.loads(saved)['final'] == EMPTY
    assert out.stat().st_mode & 0o777 == 0o600
    p = run(request(), '--output', out)
    assert p.returncode == 2 and p.stdout == b''
    assert p.stderr == b'belief-replay: output refused\n' and out.read_bytes() == saved
    link = tmp_path / 'link'
    link.symlink_to(out)
    assert run(request(), '--output', link).returncode == 2
    assert out.read_bytes() == saved


def test_explicit_empty_output_never_falls_back_to_stdout():
    doc = request([append(batch([observation(value='private-report-value')]))])
    p = run(doc, '--output', '')
    assert (p.returncode, p.stdout, p.stderr) == (
        2, b'', b'belief-replay: output refused\n')


def test_output_bound_and_input_file_unchanged(tmp_path):
    # A valid large history repeats in before/after evidence; refuse whole report.
    initial = success(request([append(batch([observation(str(i), 'v' * 3000)
                                            for i in range(200)]))]))['final']
    doc = request([dict(op='diagnostic', at=1)] * 32, initial)
    refused(doc, tmp_path)
    source = tmp_path / 'source.json'
    data = json.dumps(request()).encode()
    source.write_bytes(data)
    p = subprocess.run([sys.executable, str(CLI), str(source)], capture_output=True,
                       env=os.environ | {'PYTHONPATH': str(ROOT / 'sdk/surface-python')})
    assert p.returncode == 0 and p.stderr == b'' and json.loads(p.stdout)['final'] == EMPTY
    assert source.read_bytes() == data

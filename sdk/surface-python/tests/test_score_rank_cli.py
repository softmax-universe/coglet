"""Subprocess coverage of the opt-in, recorded-only module command."""
import json
from pathlib import Path
import subprocess
import sys

import pytest

from coglet_surface.score_rank_cli import MAX_BATCH_BYTES, MAX_MANIFEST_BYTES
from coglet_surface.recorded_score import MAX_RECORD_BYTES

PACKAGE = Path(__file__).parents[1]
FIXTURE = PACKAGE / 'tests' / 'fixtures' / 'score_rank'


def run(path):
    return subprocess.run([sys.executable, '-m', 'coglet_surface.score_rank_cli', str(path)],
                          cwd=PACKAGE, capture_output=True, timeout=10)


@pytest.fixture
def batch(tmp_path):
    # These exact bytes are produced by the documented Rust host fixture, not
    # normalized composite inputs. Mutation cases below are deliberately invalid.
    for name in ('alpha.json', 'beta.json', 'manifest.json'):
        (tmp_path / name).write_bytes((FIXTURE / name).read_bytes())
    return tmp_path / 'manifest.json'


def edit(path, mutate):
    data = json.loads(path.read_bytes())
    mutate(data)
    path.write_text(json.dumps(data))


def ranking(path):
    result = run(path)
    assert result.returncode == 0, result.stderr
    assert result.stderr == b''
    return json.loads(result.stdout)


def escalation(path, reason):
    result = run(path)
    assert result.returncode == 1
    assert result.stderr == b''
    assert json.loads(result.stdout) == {'kind': 'escalation', 'reason': reason}


def refused(path):
    result = run(path)
    assert result.returncode == 2
    assert result.stdout == b''
    assert result.stderr == b'score_rank: invalid input\n'


def test_host_bytes_to_exact_seven_twelfths(batch):
    originals = {p: p.read_bytes() for p in batch.parent.iterdir()}
    output = ranking(batch)
    assert output == {'kind': 'ranking', 'ranking': [
        {'candidate_id': 'alpha', 'numerator': 7, 'denominator': 12},
        {'candidate_id': 'beta', 'numerator': 1, 'denominator': 2},
    ], 'tied': ['alpha'], 'winner': 'alpha'}
    assert run(batch).stdout == run(batch).stdout
    assert all(p.read_bytes() == raw for p, raw in originals.items())


def test_recorded_ordinal_not_argmax_is_preserved(batch):
    # Both distributions put all mass on index 0, but host ordinal is 2/1.
    host = json.loads((batch.parent / 'alpha.json').read_bytes())
    assert host['answers']['quality']['score'] == 2
    assert host['answers']['quality']['probabilities']['q0'] == 1000000
    assert ranking(batch)['winner'] == 'alpha'


def test_exact_threshold_succeeds(batch):
    assert all(c['threshold'] == 800000 for c in json.loads(batch.read_bytes())['criteria'])
    assert ranking(batch)['ranking'][0]['numerator'] == 7


@pytest.mark.parametrize('policy,winner', [('abstain', None), ('first_declared', 'beta')])
def test_declared_order_tie_policy_is_preserved(batch, policy, winner):
    (batch.parent / 'beta.json').write_bytes((batch.parent / 'alpha.json').read_bytes())
    edit(batch, lambda d: d.update(candidate_ids=['beta', 'alpha'], tie_policy=policy))
    output = ranking(batch)
    assert output['winner'] == winner
    assert output['tied'] == ['beta', 'alpha']
    assert [r['candidate_id'] for r in output['ranking']] == ['beta', 'alpha']


def test_invalid_losing_candidate_refuses_entire_ranking(batch):
    edit(batch.parent / 'beta.json', lambda d: d['answers']['cost'].update(score=255))
    escalation(batch, 'invalid_answer')


def test_low_confidence_is_typed_escalation(batch):
    edit(batch.parent / 'beta.json', lambda d: d['answers']['cost'].update(confidence=799999))
    escalation(batch, 'low_confidence')


@pytest.mark.parametrize('mode', ['manifest_size', 'host_size', 'duplicate', 'host_duplicate',
                                  'depth', 'integer', 'float', 'cells', 'path', 'fifo'])
def test_oversized_or_duplicate_json_emits_no_partial_success(batch, mode):
    if mode == 'manifest_size':
        batch.write_bytes(b' ' * (MAX_MANIFEST_BYTES + 1))
    elif mode == 'host_size':
        (batch.parent / 'beta.json').write_bytes(b' ' * (MAX_RECORD_BYTES + 1))
    elif mode == 'duplicate':
        batch.write_bytes(batch.read_bytes().replace(b'"tie_policy":', b'"tie_policy":"abstain","tie_policy":'))
    elif mode == 'host_duplicate':
        path = batch.parent / 'beta.json'
        path.write_bytes(path.read_bytes().replace(b'"score":0', b'"score":0,"score":1'))
        escalation(batch, 'invalid_answer')
        return
    elif mode == 'depth':
        batch.write_bytes(b'[' * 10000 + b']' * 10000)
    elif mode == 'integer':
        batch.write_bytes(batch.read_bytes().replace(b'800000', b'9' * 10000))
    elif mode == 'float':
        batch.write_bytes(batch.read_bytes().replace(b'800000', b'8e5'))
    elif mode == 'cells':
        edit(batch, lambda d: d.update(candidate_ids=[str(i) for i in range(255)],
                                      criteria=d['criteria'] * 32))
    elif mode == 'path':
        edit(batch, lambda d: d['recordings']['beta'].update(cost='PRIVATE missing payload'))
    else:
        import os
        path = batch.parent / 'beta.json'
        path.unlink()
        os.mkfifo(path)
    refused(batch)


@pytest.mark.parametrize('mutate', [
    lambda d: d.update(candidate_ids=['alpha', 'alpha']),
    lambda d: d.update(extra=True),
    lambda d: d.update(tie_policy='argmax'),
    lambda d: d['criteria'][0].update(weight=True),
    lambda d: d['criteria'][0].update(threshold=1000001),
    lambda d: d['criteria'][0].update(levels=['same', 'same']),
    lambda d: d['criteria'][0].update(direction='default'),
    lambda d: d['criteria'][0].update(question_id='cost'),
    lambda d: d['recordings']['beta'].update(extra='beta.json'),
    lambda d: d['recordings']['beta'].pop('cost'),
])
def test_invalid_configuration_has_no_payload_or_partial_success(batch, mutate):
    edit(batch, mutate)
    refused(batch)


def test_direction_and_threshold_are_not_defaulted(batch):
    edit(batch, lambda d: d['criteria'][1].update(direction='higher_is_better'))
    result = ranking(batch)
    assert result['ranking'][0] == {'candidate_id': 'alpha', 'numerator': 7, 'denominator': 12}
    assert result['ranking'][1]['numerator'] == 0
    edit(batch, lambda d: d['criteria'][1].update(threshold=800001))
    escalation(batch, 'low_confidence')


def test_argument_errors_are_payload_free():
    result = subprocess.run([sys.executable, '-m', 'coglet_surface.score_rank_cli',
                             '--PRIVATE-payload'], cwd=PACKAGE, capture_output=True, timeout=10)
    assert result.returncode == 2
    assert result.stdout == b''
    assert result.stderr == b'score_rank: invalid arguments\n'


def test_total_record_bytes_are_bounded(batch):
    data = json.loads(batch.read_bytes())
    # Each file remains within its host cap; 18 reads exceed the batch cap.
    data['candidate_ids'] = [str(i) for i in range(9)]
    data['recordings'] = {i: {'quality': 'alpha.json', 'cost': 'alpha.json'}
                          for i in data['candidate_ids']}
    batch.write_text(json.dumps(data))
    path = batch.parent / 'alpha.json'
    raw = path.read_bytes()
    path.write_bytes(raw + b' ' * (MAX_RECORD_BYTES - len(raw)))
    assert MAX_BATCH_BYTES == 16 * MAX_RECORD_BYTES
    refused(batch)

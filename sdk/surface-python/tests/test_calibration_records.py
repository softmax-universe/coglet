"""Collector acceptance through the existing offline CLI, not duplicate math."""
from copy import deepcopy
from dataclasses import replace
import builtins
import json
from pathlib import Path
import socket
import subprocess
import sys

import pytest

from coglet_surface.decision import ChoiceAnswer, LegalMenu
from coglet_surface.score import ScoreAnswer, ScoreScale
from coglet_surface.calibration_records import (
    CalibrationChoice, CalibrationScore, MAX_CALIBRATION_BYTES,
    MAX_CALIBRATION_RECORDS, collect_calibration_records,
)

ROOT = Path(__file__).resolve().parents[3]


def choice(identity='choice', question='route.v1', confidence=800_000):
    return CalibrationChoice(identity, question, LegalMenu([('a', object()), ('b', object())]),
                             ChoiceAnswer('b', {'a': 900_000, 'b': 100_000}, confidence))


def score(identity='score', question='route.v1', confidence=850_000):
    return CalibrationScore(identity, question, ScoreScale(['low', 'high']),
                            ScoreAnswer(0, {'low': 100_000, 'high': 900_000}, confidence))


def rows(records):
    return [json.loads(line) for line in collect_calibration_records(records).splitlines()]


def report(tmp_path, records, outcomes):
    decisions = tmp_path / 'decisions.jsonl'
    labels = tmp_path / 'outcomes.jsonl'
    decisions.write_text(collect_calibration_records(records), encoding='utf-8')
    labels.write_text(''.join(json.dumps(row) + '\n' for row in outcomes), encoding='utf-8')
    before = [(p.read_bytes(), p.stat().st_mtime_ns) for p in (decisions, labels)]
    result = subprocess.run([sys.executable, '-B', '-m', 'tools.offline', 'decision',
                             'calibration', '--decisions', str(decisions),
                             '--outcomes', str(labels)], cwd=ROOT, check=True,
                            capture_output=True, text=True)
    assert before == [(p.read_bytes(), p.stat().st_mtime_ns) for p in (decisions, labels)]
    return json.loads(result.stdout)['questions'][0]


def labels():
    return [dict(decision_id='choice', question='route.v1', correct=True),
            dict(decision_id='score', question='route.v1', correct=False)]


def test_valid_choice_and_score_keep_reported_confidence():
    assert [r['confidence_millionths'] for r in rows([score(), choice()])] == [800_000, 850_000]


@pytest.mark.parametrize('confidence', [0, 1, 499_999, 500_000, 1_000_000])
def test_ties_low_confidence_non_argmax_and_zero_ordinal(confidence):
    c, s = choice(confidence=confidence), score(confidence=confidence)
    for records in [[c, s], [replace(c, answer=replace(c.answer, probabilities={'a': 500_000, 'b': 500_000})),
                             replace(s, answer=replace(s.answer, probabilities={'low': 500_000, 'high': 500_000}))]]:
        assert [r['confidence_millionths'] for r in rows(records)] == [confidence, confidence]


def test_exact_existing_calibration_schema():
    assert rows([choice()]) == [dict(decision_id='choice', question='route.v1', confidence_millionths=800_000)]
    assert collect_calibration_records([choice()]) == (
        '{"confidence_millionths":800000,"decision_id":"choice","question":"route.v1"}\n')
    assert collect_calibration_records([]) == collect_calibration_records(()) == ''


def test_output_consumed_by_existing_report(tmp_path):
    actual = report(tmp_path, [choice(), score()], labels())
    bucket = actual['bins'][8]
    assert bucket['mean_confidence_millionths'] == 825_000
    assert bucket['observed_accuracy_millionths'] == 500_000
    assert bucket['calibration_error_millionths'] == 325_000
    assert actual['coverage_millionths'] == 1_000_000


def test_missing_outcomes_remain_unknown(tmp_path):
    records = [choice(), score(), choice('missing', confidence=890_000)]
    actual = report(tmp_path, records, labels())
    assert actual['sample_count'] == 3
    assert actual['missing_outcome_count'] == 1
    assert actual['coverage_millionths'] == 666_667
    assert actual['observed_accuracy_millionths'] == 500_000
    assert actual['bins'][8]['mean_confidence_millionths'] == 825_000
    assert actual['bins'][8]['calibration_error_millionths'] == 325_000
    unknown = report(tmp_path, records, [])
    assert unknown['coverage_millionths'] == 0
    assert unknown['observed_accuracy_millionths'] is None
    assert unknown['expected_calibration_error_millionths'] is None
    assert unknown['bins'][8]['mean_confidence_millionths'] is None


@pytest.mark.parametrize('answer', [None, {}, Exception('private backend error'),
    ChoiceAnswer('other', {'a': 500_000, 'b': 500_000}, 0),
    ChoiceAnswer('b', {'a': 500_000, 'b': 499_999}, 0),
    ChoiceAnswer('b', {'a': 1_000_000}, 0),
    ScoreAnswer(2, {'low': 500_000, 'high': 500_000}, 0),
    ScoreAnswer(True, {'low': 500_000, 'high': 500_000}, 0),
    ScoreAnswer(0, [('low', 500_000), ('high', 500_000)], 0)])
def test_late_refusal_is_atomic(answer, capsys):
    for record in (choice('late'), score('late')):
        inputs = [choice(), replace(record, answer=answer)]
        with pytest.raises(ValueError):
            collect_calibration_records(inputs)
    assert capsys.readouterr() == ('', '')


@pytest.mark.parametrize('value', [-1, 1_000_001, True, 0.5, float('nan'), float('inf'), None])
@pytest.mark.parametrize('field', ['confidence', 'probabilities'])
def test_invalid_probability_fields(value, field):
    for record in (choice(), score()):
        distribution = dict.fromkeys(record.answer.probabilities, value)
        with pytest.raises(ValueError):
            collect_calibration_records([replace(record, answer=replace(
                record.answer, **{field: value if field == 'confidence' else distribution}))])


@pytest.mark.parametrize('identity', ['', 'x' * 257, '\ud800', '\udfff', None, True])
@pytest.mark.parametrize('field', ['decision_id', 'question'])
def test_identity_refusals(identity, field):
    with pytest.raises(ValueError):
        collect_calibration_records([replace(choice(), **{field: identity})])


def test_exact_unicode_scalar_identity_and_version_isolation():
    identities = ['😀' * 256, 'é', 'e\u0301', ' ', 'a\n\u0000', 'Route.v1', 'route.v2']
    actual = rows([choice(x, x) for x in identities])
    assert [r['decision_id'] for r in actual] == sorted(identities)
    assert [r['question'] for r in actual] == sorted(identities)
    with pytest.raises(ValueError, match='duplicate'):
        collect_calibration_records([choice(), score('choice', 'other.v2')])


def test_replay_order_and_effect_isolation(monkeypatch):
    def forbidden(*args, **kwargs):
        raise AssertionError('collector performed an effect')
    c, s = choice(), score()
    menu = LegalMenu([('a', forbidden), ('b', {'private payload': forbidden})])
    c = replace(c, menu=menu)
    inputs = [s, c]
    before = deepcopy([c.answer, s.answer])
    monkeypatch.setattr(builtins, 'open', forbidden)
    monkeypatch.setattr(socket, 'socket', forbidden)
    monkeypatch.setattr(subprocess, 'run', forbidden)
    result = collect_calibration_records(inputs)
    assert result == collect_calibration_records(tuple(reversed(inputs)))
    assert inputs == [s, c]
    assert [c.answer, s.answer] == before
    assert menu.labels == ('a', 'b')
    assert 'private payload' not in result
    assert menu.select(c.answer, threshold=0).candidate is menu._candidates['b']


def test_exact_types_no_arbitrary_iterators_or_subclass_callbacks():
    class TrapList(list):
        def __iter__(self):
            raise AssertionError('iterator invoked')
        def __len__(self):
            raise AssertionError('length invoked')
    class TrapChoice(CalibrationChoice):
        def __getattribute__(self, name):
            raise AssertionError('record callback invoked')
    class TrapMenu(LegalMenu):
        def select(self, *args, **kwargs):
            raise AssertionError('selector callback invoked')
    class TrapAnswer(ChoiceAnswer):
        def __getattribute__(self, name):
            raise AssertionError('answer callback invoked')
    for bad in [TrapList(), iter([choice()]), {}, None]:
        with pytest.raises(ValueError):
            collect_calibration_records(bad)
    for bad in [TrapChoice('x', 'q.v1', None, None), {},
                replace(choice(), menu=TrapMenu([('a', 0), ('b', 1)])),
                replace(choice(), answer=TrapAnswer('a', {}, 0)),
                replace(score(), scale=['low', 'high'])]:
        with pytest.raises(ValueError):
            collect_calibration_records([bad])


def test_record_and_output_limits():
    records = [choice(str(i)) for i in range(MAX_CALIBRATION_RECORDS)]
    assert len(rows(records)) == MAX_CALIBRATION_RECORDS
    with pytest.raises(ValueError, match='8192'):
        collect_calibration_records(records + [choice('over')])
    # Two max-length astral identities make escaped output exceed 8 MiB well
    # within the count cap. Each record alone remains legal to the old reader.
    large = [choice(str(i) + '😀' * 250, '😀' * 256) for i in range(1400)]
    assert len(collect_calibration_records(large[:1]).encode()) < MAX_CALIBRATION_BYTES
    with pytest.raises(ValueError, match='8 MiB'):
        collect_calibration_records(large)


def test_example_runs_and_report_accepts_output(tmp_path):
    example = Path(__file__).parents[1] / 'examples/calibration_records.py'
    result = subprocess.run([sys.executable, str(example)], check=True, capture_output=True, text=True)
    assert result.stdout == collect_calibration_records([choice(), score()])

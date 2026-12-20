"""Offline collector acceptance, including the actual report CLI (not a clone)."""
from copy import deepcopy
from dataclasses import replace
import json
from pathlib import Path
import subprocess
import sys

import pytest

from coglet_surface import ChoiceAnswer, LegalMenu
from coglet_surface.paired_choice_eval import (
    MAX_EVAL_BYTES, MAX_EVAL_PAIRS, RecordedChoice, collect_paired_choices,
)

ROOT = Path(__file__).resolve().parents[3]
REPORT = ['-B', '-m', 'tools.offline', 'decision', 'eval']


def pair(case_id='case', labels=('a', 'b'), choices=('a', 'b'), confidence=0):
    distribution = dict.fromkeys(labels, 0)
    distribution[labels[0]] = 1_000_000
    return tuple(RecordedChoice(case_id, LegalMenu([(x, object()) for x in order]),
                                labels[0], ChoiceAnswer(choice, distribution.copy(), confidence))
                 for order, choice in zip((labels, labels[::-1]), choices))


def report(data):
    result = subprocess.run([sys.executable, *REPORT, '-'], input=data,
                            capture_output=True, text=True, check=True, cwd=ROOT)
    return json.loads(result.stdout)


def test_reversal_preserves_choices_not_indices_and_hand_computed_worse_pick():
    pairs = [pair('both-right', choices=('a', 'a')),
             pair('one-wrong'), pair('both-wrong', choices=('b', 'b'))]
    data = collect_paired_choices(pairs)
    records = [json.loads(line) for line in data.splitlines()]
    assert records[0] == dict(case_id='both-right', order='forward',
                              candidates=['a', 'b'], correct='a', choice='a')
    assert records[1]['candidates'] == ['b', 'a']
    assert records[1]['choice'] == 'a'  # position changed, identity did not
    actual = report(data)
    assert actual['summary'] == dict(records=6, cases=3, complete_pairs=3,
                                    forward_records=3, reverse_records=3,
                                    worse_correct_cases=1, worse_accuracy=1/3,
                                    disagreements=1)
    assert report(collect_paired_choices(pairs[::-1])) == actual


@pytest.mark.parametrize('size', [2, 255])
def test_candidate_boundaries(size):
    labels = tuple(str(x) for x in range(size))
    data = collect_paired_choices([pair(labels=labels, choices=('0', labels[-1]))])
    assert report(data)['summary']['complete_pairs'] == 1


@pytest.mark.parametrize('labels', [('é', 'e\u0301', '雪', '😀'), ('x' * 128, 'y'),
                                    ('a\n', 'b\u2028')])
def test_unicode_labels_exact_identity(labels):
    records = [json.loads(x) for x in collect_paired_choices([
        pair('案😀', labels, (labels[0], labels[1]))]).splitlines()]
    assert records[0]['candidates'] == list(labels)
    assert records[1]['candidates'] == list(labels[::-1])
    assert report('\n'.join(json.dumps(x) for x in records))['summary']['disagreements'] == 1


@pytest.mark.parametrize('label', ['', ' ', 'x' * 129, '\ud800', 1])
def test_report_label_contract(label):
    good = pair()
    for field in ['case_id', 'correct']:
        with pytest.raises(ValueError):
            collect_paired_choices([(replace(good[0], **{field: label}), good[1])])
    # Host-valid but report-invalid labels must not be truncated or normalized.
    if label in (' ', 'x' * 129):
        with pytest.raises(ValueError):
            collect_paired_choices([pair(labels=(label, 'b'), choices=(label, 'b'))])


@pytest.mark.parametrize('confidence', [0, 1, 499_999, 500_000, 1_000_000])
def test_tie_low_confidence_and_nonargmax_preserve_recorded_pick(confidence):
    forward, reverse = pair(confidence=confidence)
    tie = ChoiceAnswer('b', {'a': 500_000, 'b': 500_000}, confidence)
    data = collect_paired_choices([(replace(forward, answer=tie), reverse)])
    assert [json.loads(x)['choice'] for x in data.splitlines()] == ['b', 'b']


@pytest.mark.parametrize('answer', [None, {}, Exception('private failure'),
    ChoiceAnswer('c', {'a': 500_000, 'b': 500_000}, 0),
    ChoiceAnswer('a', {'a': 1_000_000}, 0),
    ChoiceAnswer('a', {'a': 1_000_000, 'b': 0, 'c': 0}, 0),
    ChoiceAnswer('a', {'a': 500_000, 'b': 499_999}, 0),
    ChoiceAnswer('a', [('a', 500_000), ('a', 500_000)], 0)])
def test_malformed_failed_answers_no_partial_pair(answer):
    forward, reverse = pair()
    for records in [(replace(forward, answer=answer), reverse),
                    (forward, replace(reverse, answer=answer))]:
        with pytest.raises(ValueError):
            collect_paired_choices([pair('valid-first'), records])


@pytest.mark.parametrize('value', [-1, 1_000_001, True, 0.5, float('nan'), float('inf'), None])
@pytest.mark.parametrize('field', ['confidence', 'probabilities'])
def test_nonfinite_out_of_range_and_noninteger_answer_fields(value, field):
    forward, reverse = pair()
    change = value if field == 'confidence' else {'a': value, 'b': 0}
    with pytest.raises(ValueError):
        collect_paired_choices([(forward, replace(reverse, answer=replace(reverse.answer, **{field: change})))])


@pytest.mark.parametrize('change', [dict(case_id='other'), dict(correct='b'),
    dict(menu=LegalMenu([('a', 0), ('b', 1)])),
    dict(menu=LegalMenu([('c', 0), ('a', 1)])), dict(menu=['b', 'a'])])
def test_refuse_mismatched_case_truth_menu(change):
    forward, reverse = pair()
    with pytest.raises(ValueError):
        collect_paired_choices([(forward, replace(reverse, **change))])


def test_duplicate_missing_and_arbitrary_shuffle():
    for entries in [[('a', 0), ('a', 1)], [('a', 0)], [(str(i), 0) for i in range(256)]]:
        with pytest.raises(ValueError):
            LegalMenu(entries)
    forward, reverse = pair(labels=('a', 'b', 'c'))
    shuffled = replace(reverse, menu=LegalMenu([('b', 0), ('c', 0), ('a', 0)]))
    for pairs in [[], [(forward,)], [(forward, reverse, forward)],
                  [(forward, shuffled)], [pair(), pair()], [(forward, None)]]:
        with pytest.raises(ValueError):
            collect_paired_choices(pairs)


def test_replay_unchanged_inputs_and_no_model_or_effect(monkeypatch):
    def forbidden(*args, **kwargs):
        raise AssertionError('no I/O, provider call or candidate execution')
    import socket
    monkeypatch.setattr(socket, 'socket', forbidden)
    monkeypatch.setattr(subprocess, 'run', forbidden)
    menu = LegalMenu([('a', forbidden), ('b', {'action': forbidden})])
    answer = ChoiceAnswer('a', {'a': 500_000, 'b': 500_000}, 0)
    original = deepcopy(answer)
    inputs = [(RecordedChoice('case', menu, 'a', answer),
               RecordedChoice('case', LegalMenu([('b', forbidden), ('a', forbidden)]), 'a', answer))]
    first = collect_paired_choices(inputs)
    assert collect_paired_choices(inputs) == first
    assert answer == original
    assert menu.labels == ('a', 'b')
    assert menu.select(answer, threshold=0).candidate is forbidden
    output = json.loads(first.splitlines()[0])
    output['candidates'].clear()
    assert collect_paired_choices(inputs) == first


def test_pair_and_byte_bounds_and_late_refusal():
    pairs = [pair(str(i)) for i in range(MAX_EVAL_PAIRS)]
    assert len(collect_paired_choices(pairs).splitlines()) == 2 * MAX_EVAL_PAIRS
    with pytest.raises(ValueError, match='5000'):
        collect_paired_choices(pairs + [pair('over')])
    # Each pair is valid alone; the whole batch exceeds the report byte limit.
    labels = tuple(f'{i:03}' + '😀' * 125 for i in range(255))
    big = [pair(str(i), labels, (labels[0], labels[1])) for i in range(6)]
    assert len(collect_paired_choices(big[:1]).encode()) < MAX_EVAL_BYTES
    with pytest.raises(ValueError, match='byte limit'):
        collect_paired_choices(big)


def test_example_runs_offline_and_actual_report_accepts_it():
    example = Path(__file__).parents[1] / 'examples/paired_choice_eval.py'
    result = subprocess.run([sys.executable, str(example)], check=True,
                            capture_output=True, text=True)
    actual = report(result.stdout)
    assert actual['summary']['worse_accuracy'] == 1/3
    assert actual['summary']['disagreements'] == 1

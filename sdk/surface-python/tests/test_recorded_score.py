"""Host result_json byte fixtures (sorted serde_json object keys, integer units)."""
import copy
import json
from pathlib import Path

import pytest

from coglet_surface.decision import Escalation, EscalationReason
from coglet_surface.recorded_score import (
    MAX_RECORD_BYTES, decode_recorded_score, select_recorded_score,
)
from coglet_surface.score import ScoreAnswer, ScoreResult, ScoreScale

# Exact result_json().to_string() shape from crates/coglet-llm/src/decide.rs.
HOST = b'{"answers":{"risk":{"confidence":800000,"kind":"score","probabilities":{"high":500000,"low":500000},"score":1}},"usage":{"cost_microunits":4,"input_tokens":23}}'
LEVELS = ['low', 'high']


def encode(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(',', ':')).encode()


def select(raw=HOST, levels=None, threshold=800000, question='risk'):
    return select_recorded_score(raw, question=question, scale=ScoreScale(levels or LEVELS), threshold=threshold)


def invalid(raw):
    assert select(raw) == Escalation(EscalationReason.INVALID_ANSWER)


def test_host_bytes_ties_order_and_confidence_independent_of_score():
    original = bytes(HOST)
    levels = LEVELS.copy()
    scale = ScoreScale(levels)
    assert decode_recorded_score(HOST, question='risk', scale=scale) == ScoreAnswer(1, {'high':500000, 'low':500000}, 800000)
    assert select(HOST) == ScoreResult(1, 'high', 800000)
    assert select(HOST, levels=['high', 'low']) == ScoreResult(1, 'low', 800000)
    assert select(HOST, threshold=800001) == Escalation(EscalationReason.LOW_CONFIDENCE)
    value = json.loads(HOST)
    value['answers']['risk']['probabilities'] = {'low': 1000000, 'high': 0}
    assert select(encode(value)) == ScoreResult(1, 'high', 800000)  # not argmax
    value['answers']['risk']['score'] = 0
    assert select(encode(value)) == ScoreResult(0, 'low', 800000)
    assert levels == LEVELS and HOST == original and scale.levels == tuple(LEVELS)


def test_255_levels_unicode_and_input_snapshot():
    levels = ['é', 'e\u0301'] + [f'級{i}' for i in range(253)]
    scale = ScoreScale(levels)
    probs = dict.fromkeys(levels, 0)
    probs[levels[0]] = 1000000
    data = {'answers': {'注意': {'kind':'score', 'score':254, 'confidence':1000000, 'probabilities':probs}}, 'usage':{'input_tokens':0, 'cost_microunits':0}}
    before = copy.deepcopy(data)
    raw = encode(data)
    assert select_recorded_score(raw, question='注意', scale=scale, threshold=1000000) == ScoreResult(254, levels[254], 1000000)
    assert data == before
    levels.reverse()
    assert scale.levels[0] == 'é'
    decoded = decode_recorded_score(raw, question='注意', scale=scale)
    decoded.probabilities.clear()
    assert select_recorded_score(raw, question='注意', scale=scale, threshold=0).ordinal == 254


@pytest.mark.parametrize('field,value', [
    ('score', True), ('score', 1.0), ('score', -1), ('score', 2), ('score', 256),
    ('score', None), ('score', '1'), ('confidence', True), ('confidence', 1.0),
    ('confidence', -1), ('confidence', 1000001), ('confidence', None),
    ('kind', 'choice'), ('kind', 'Score'), ('kind', None), ('kind', []),
    ('probabilities', {}), ('probabilities', []), ('probabilities', {'low':1000000}),
    ('probabilities', {'low':500000, 'high':499999}),
    ('probabilities', {'low':500000, 'high':500001}),
    ('probabilities', {'low':500000, 'alien':500000}),
    ('probabilities', {'low':True, 'high':999999}),
    ('probabilities', {'low':500000.0, 'high':500000}),
    ('probabilities', {'low':-1, 'high':1000001}),
])
def test_malformed_selected_fields(field, value):
    data = json.loads(HOST)
    data['answers']['risk'][field] = value
    invalid(encode(data))


@pytest.mark.parametrize('field', ['kind', 'score', 'probabilities', 'confidence'])
def test_missing_fields(field):
    data = json.loads(HOST)
    del data['answers']['risk'][field]
    invalid(encode(data))


@pytest.mark.parametrize('raw', [
    b'', b'null', b'[]', b'{}', HOST + b'{}', HOST + b'x', b'\xff',
    HOST.replace(b'800000', b'NaN'), HOST.replace(b'800000', b'Infinity'),
    HOST.replace(b'800000', b'-Infinity'), HOST.replace(b'800000', b'1e1000'),
    HOST.replace(b'800000', b'1e0'), HOST.replace(b'800000', b'0.0'),
    HOST.replace(b'"score":1', b'"score":1,"score":0'),
    HOST.replace(b'"confidence":800000', b'"confidence":800000,"confid\\u0065nce":800000'),
    HOST.replace(b'"high":500000', b'"high":500000,"high":0'),
    HOST.replace(b'"input_tokens":23', b'"input_tokens":23,"input_tokens":23'),
    HOST.replace(b'"answers":', b'"extra":0,"answers":'),
    HOST.replace(b'"score":1', b'"extra":0,"score":1'),
    HOST.replace(b'"low"', b'"\\ud800"'),
    HOST.decode(), bytearray(HOST), None, 1,
])
def test_strict_json_and_exact_bytes_type(raw):
    invalid(raw)


def test_missing_question_backend_failure_and_low_confidence_are_distinct():
    assert select(question='absent') == Escalation(EscalationReason.INVALID_ANSWER)
    assert select(RuntimeError('not inspected')) == Escalation(EscalationReason.BACKEND_ERROR)
    assert select(threshold=900000) == Escalation(EscalationReason.LOW_CONFIDENCE)
    assert isinstance(decode_recorded_score(HOST, question='risk', scale=ScoreScale(LEVELS)), ScoreAnswer)


@pytest.mark.parametrize('mutate', [
    lambda d: d.update(usage={}),
    lambda d: d['usage'].update(input_tokens=True),
    lambda d: d['usage'].update(cost_microunits=2**64),
    lambda d: d['usage'].update(input_tokens=-1),
    lambda d: d['usage'].update(extra=0),
    lambda d: d.update(answers={}),
    lambda d: d.update(answers={'risk':None}),
    lambda d: d['answers'].update(other={'kind':'error', 'error':'backend failed'}),
    lambda d: d['answers'].update(other={'kind':'noul', 'noul':1000001}),
])
def test_invalid_envelopes_or_other_host_answers_refuse_without_partial_result(mutate):
    data = json.loads(HOST)
    mutate(data)
    invalid(encode(data))


def test_host_multi_question_and_u64_usage():
    data = json.loads(HOST)
    data['usage'] = {'input_tokens':2**64-1, 'cost_microunits':2**64-1}
    data['answers']['other'] = {'kind':'noul', 'noul':750000}
    data['answers']['menu'] = {'kind':'choice', 'choice':'a', 'probabilities':{'a':600000, 'b':400000}, 'confidence':800000}
    assert select(encode(data)) == ScoreResult(1, 'high', 800000)


def test_bounded_bytes_objects_depth_strings_and_question_count():
    invalid(b' ' * (MAX_RECORD_BYTES + 1))
    assert select(HOST + b' ' * (MAX_RECORD_BYTES - len(HOST))) == ScoreResult(1, 'high', 800000)
    invalid(b'{"a":' * 10000 + b'0' + b'}' * 10000)
    invalid(b'{"a":[' + b'0,' * 10000 + b'0]}')
    invalid(HOST.replace(b'"low"', b'"' + b'x' * 1025 + b'"'))
    invalid(HOST.replace(b'"low"', b'"' + b'\\u0061' * 1025 + b'"'))
    data = json.loads(HOST)
    data['answers'].update({f'q{i}':{'kind':'noul', 'noul':0} for i in range(31)})
    assert select(encode(data)).ordinal == 1
    data['answers']['too_many'] = {'kind':'noul', 'noul':0}
    invalid(encode(data))
    # Maximum host object count and distribution width are accepted.
    levels = [str(i) for i in range(255)]
    answer = {'kind':'score', 'score':254, 'confidence':0, 'probabilities':dict.fromkeys(levels, 0)}
    answer['probabilities']['0'] = 1000000
    data['answers'] = {f'q{i}':answer for i in range(32)}
    assert select(encode(data), levels=levels, question='q0', threshold=0).ordinal == 254


@pytest.mark.parametrize('question', ['', 'x'*1025, '\ud800', None, True])
def test_invalid_question_configuration_raises(question):
    with pytest.raises(ValueError):
        select(question=question)


@pytest.mark.parametrize('threshold', [True, 1.0, -1, 1000001])
def test_existing_threshold_validation_is_not_changed(threshold):
    with pytest.raises(ValueError):
        select(RuntimeError(), threshold=threshold)


def test_public_markdown_example_is_executable():
    text = (Path(__file__).parents[1] / 'RECORDED_SCORE.md').read_text()
    example = text.split('```python\n', 1)[1].split('```', 1)[0]
    exec(compile(example, 'RECORDED_SCORE.md', 'exec'), {})

"""Caller-owned recorded host Choice routing; no provider or execution path."""
import json

import pytest

from coglet_surface.decision import (
    ChoiceAnswer, Escalation, EscalationReason, LegalMenu, Selected,
)
from coglet_surface.recorded_choice import (
    MAX_RECORD_BYTES, MAX_RECORD_CONTAINERS, MAX_RECORD_DEPTH,
    select_recorded_choice,
)


def host_result(**changes):
    # Exact result_json shape from crates/coglet-llm/src/decide.rs, including
    # another kind first: selection must never default to the first answer.
    answer = dict(kind='choice', choice='wait',
                  probabilities={'go': 100000, 'wait': 900000}, confidence=900000)
    answer.update(changes)
    return {'answers': {'screen': {'kind': 'noul', 'noul': 200000}, 'move': answer},
            'usage': {'input_tokens': 23, 'cost_microunits': 4}}


def route(recording, *, menu=None, question='move', threshold=800000):
    if menu is None:
        menu = LegalMenu([('go', object()), ('wait', object())])
    return select_recorded_choice(menu, recording, question=question, threshold=threshold)


def invalid(result):
    assert result == Escalation(EscalationReason.INVALID_ANSWER)


def test_host_recording_selects_exact_original_candidate():
    go, wait = {'action': 'go'}, {'action': 'wait'}
    menu = LegalMenu([('go', go), ('wait', wait)])
    for raw in (json.dumps(host_result()), json.dumps(host_result()).encode()):
        selected = route(raw, menu=menu)
        assert isinstance(selected, Selected)
        assert selected.label == 'wait' and selected.confidence == 900000
        assert selected.candidate is wait
    # Identity survives later caller-owned mutation; no synthesized action.
    wait['changed'] = True
    assert route(json.dumps(host_result()), menu=menu).candidate is wait


def test_named_question_is_required_and_wrong_kind_refuses():
    raw = json.dumps(host_result())
    menu = LegalMenu([('go', 1), ('wait', 2)])
    with pytest.raises(TypeError):
        select_recorded_choice(menu, raw, threshold=0)
    for name in ('', None, True, 'x' * 257, '\ud800'):
        with pytest.raises(ValueError):
            route(raw, question=name)
    invalid(route(raw, question='absent'))
    invalid(route(raw, question='screen'))
    invalid(route(raw, question='Move'))
    invalid(route(json.dumps(host_result(kind='score'))))
    for threshold in (True, 0.9, -1, 1000001):
        with pytest.raises(ValueError):
            route(raw, threshold=threshold)


@pytest.mark.parametrize('field,value', [
    ('confidence', True), ('confidence', 900000.0), ('confidence', '900000'),
    ('confidence', None), ('confidence', -1), ('confidence', 1000001),
    ('probabilities', {'go': True, 'wait': 999999}),
    ('probabilities', {'go': 100000.0, 'wait': 900000}),
    ('probabilities', {'go': '100000', 'wait': 900000}),
])
def test_duplicate_fields_and_noninteger_probabilities_refuse(field, value):
    invalid(route(json.dumps(host_result(**{field: value}))))
    raw = json.dumps(host_result())
    for before, after in [
        ('"answers":', '"answers":{},"answers":'),
        ('"move":', '"move":{},"move":'),
        ('"kind": "choice"', '"kind":"score","kind":"choice"'),
        ('"wait": 900000', '"wait":0,"wait":900000'),
        ('"input_tokens": 23', '"input_tokens":0,"input_tokens":23'),
        ('"move":', '"m\\u006fve":{},"move":'),
    ]:
        assert before in raw
        invalid(route(raw.replace(before, after)))
    for literal in ('NaN', 'Infinity', '-Infinity'):
        invalid(route(raw.replace('900000', literal)))


def test_invalid_distribution_and_low_confidence_reuse_menu_routing():
    menu = LegalMenu([('go', 1), ('wait', 2)])
    for changes in (
        {'probabilities': {'wait': 1000000}},
        {'probabilities': {'go': 0, 'wait': 900000}},
        {'probabilities': {'go': 0, 'wait': 1000000, 'extra': 0}},
        {'probabilities': []}, {'choice': 'elsewhere'},
        {'confidence': 799999}, {'confidence': 800000},
    ):
        result = host_result(**changes)
        answer = result['answers']['move']
        local = ChoiceAnswer(answer['choice'], answer['probabilities'], answer['confidence'])
        assert route(json.dumps(result), menu=menu) == menu.select(local, threshold=800000)
    assert route(json.dumps(host_result(confidence=799999)), menu=menu).reason is EscalationReason.LOW_CONFIDENCE
    assert route(json.dumps(host_result(choice='elsewhere')), menu=menu).reason is EscalationReason.UNOFFERED_CHOICE


def test_byte_depth_and_container_limits_refuse_before_selection(monkeypatch):
    calls = []
    original = LegalMenu.select

    def spy(self, *args, **kwargs):
        calls.append(1)
        return original(self, *args, **kwargs)

    monkeypatch.setattr(LegalMenu, 'select', spy)
    raw = json.dumps(host_result())
    # Inclusive byte boundary, counting UTF-8 bytes rather than Python chars.
    assert isinstance(route(raw + ' ' * (MAX_RECORD_BYTES - len(raw))), Selected)
    assert len(calls) == 1
    calls.clear()
    for value in (
        raw + ' ' * (MAX_RECORD_BYTES - len(raw) + 1),
        (' ' * MAX_RECORD_BYTES).encode() + b' ',
        'é' * (MAX_RECORD_BYTES // 2 + 1),
        '[' * (MAX_RECORD_DEPTH + 1) + '0' + ']' * (MAX_RECORD_DEPTH + 1),
        '[' + ','.join('{}' for _ in range(MAX_RECORD_CONTAINERS)) + ']',
        b'\xff', '\ud800', raw + ' trailing', {'answers': {}},
    ):
        invalid(route(value))
    assert calls == []
    # Extra metadata under an unrelated answer is still subject to global bounds.
    result = host_result()
    result['answers']['screen']['extra'] = [[[]]]
    invalid(route(json.dumps(result).replace('[[[]]]', '[' * 65 + '0' + ']' * 65)))
    assert calls == []


def test_recorded_result_adapter_never_executes_callable_candidates():
    def forbidden():
        raise AssertionError('candidate was executed')
    menu = LegalMenu([('go', forbidden), ('wait', forbidden)])
    assert route(json.dumps(host_result()), menu=menu).candidate is forbidden
    invalid(route('not JSON', menu=menu))
    assert route(json.dumps(host_result(confidence=0)), menu=menu).reason is EscalationReason.LOW_CONFIDENCE


@pytest.mark.parametrize('mutate', [
    lambda r: r.update(extra=1), lambda r: r.pop('usage'),
    lambda r: r.update(answers=[]), lambda r: r.update(answers={}),
    lambda r: r['usage'].update(input_tokens=True),
    lambda r: r['usage'].update(cost_microunits=2**64),
    lambda r: r['answers']['move'].update(extra=1),
    lambda r: r['answers']['move'].pop('choice'),
    lambda r: r['answers'].update({str(i): {} for i in range(33)}),
])
def test_malformed_envelopes_refuse(mutate):
    result = host_result()
    mutate(result)
    invalid(route(json.dumps(result)))

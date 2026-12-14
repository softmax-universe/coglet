"""Local-only acceptance for ordered Score scales and recorded answers."""
import pytest

from coglet_surface.decision import Escalation, EscalationReason
from coglet_surface.score import ScoreAnswer, ScoreResult, ScoreScale


def _cover(levels, chosen=0):
    probabilities = {label: 0 for label in levels}
    probabilities[levels[chosen]] = 1_000_000
    return probabilities


@pytest.mark.parametrize('size,valid', [(1, False), (2, True), (255, True), (256, False)])
def test_scale_cardinality(size, valid):
    levels = [str(i) for i in range(size)]
    if not valid:
        with pytest.raises(ValueError):
            ScoreScale(levels)
        return
    scale = ScoreScale(levels)
    assert scale.levels == tuple(levels)
    for ordinal in (0, size - 1):
        result = scale.select(
            ScoreAnswer(ordinal, _cover(scale.levels, ordinal), 1_000_000), threshold=0,
        )
        assert result == ScoreResult(ordinal, levels[ordinal], 1_000_000)


@pytest.mark.parametrize('levels', [
    [], ['a'], ['a'] * 256,
    ['', 'b'], ['a', 'a'], ['a', 1], [None, 'b'],
    ['a' * 1025, 'b'], ['é' * 513, 'b'], ['\ud800', 'b'],
    (b'a', 'b'),
])
def test_empty_duplicate_and_invalid_labels_rejected(levels):
    with pytest.raises(ValueError):
        ScoreScale(levels)


def test_unicode_scalar_boundary_and_exact_identity():
    levels = ['高', 'é', 'e\u0301', 'é' * 512]
    scale = ScoreScale(levels)
    assert scale.levels == tuple(levels)
    probabilities = {levels[0]: 0, levels[1]: 0, levels[2]: 1_000_000, levels[3]: 0}
    for ordinal, want in enumerate(levels):
        result = scale.select(ScoreAnswer(ordinal, probabilities, 1_000_000), threshold=0)
        assert result == ScoreResult(ordinal, want, 1_000_000)
    swapped = dict(probabilities)
    del swapped['é']
    swapped['É'] = 0
    assert scale.select(ScoreAnswer(0, swapped, 1_000_000), threshold=0) == Escalation(
        EscalationReason.INVALID_ANSWER,
    )


@pytest.mark.parametrize('ordinal', [-1, 2, 255, 256, True, False, 0.0, 1.0, '1', None])
def test_non_int_and_out_of_range_ordinals_refuse(ordinal):
    scale = ScoreScale(['low', 'high'])
    assert scale.select(
        ScoreAnswer(ordinal, _cover(scale.levels, 1), 1_000_000), threshold=0,
    ) == Escalation(EscalationReason.INVALID_ANSWER)


@pytest.mark.parametrize('value', [-1, 1_000_001, True, False, 0.0, 1.0,
                                 float('nan'), float('inf'), '1000000', None])
def test_invalid_probability_and_threshold_rejected(value):
    scale = ScoreScale(['low', 'high'])
    with pytest.raises(ValueError):
        scale.select(None, threshold=value)
    assert scale.select(ScoreAnswer(1, {'low': 250_000, 'high': 750_000}, value), threshold=0) == Escalation(
        EscalationReason.INVALID_ANSWER,
    )
    assert scale.select(ScoreAnswer(1, {'low': value, 'high': 0}, 1_000_000), threshold=0) == Escalation(
        EscalationReason.INVALID_ANSWER,
    )


@pytest.mark.parametrize('confidence,selected', [(799_999, False), (800_000, True), (800_001, True)])
def test_threshold_minus_equal_plus(confidence, selected):
    scale = ScoreScale(['low', 'high'])
    result = scale.select(
        ScoreAnswer(1, {'low': 250_000, 'high': 750_000}, confidence), threshold=800_000,
    )
    assert isinstance(result, ScoreResult) is selected
    if selected:
        assert result == ScoreResult(1, 'high', confidence)
    else:
        assert result == Escalation(EscalationReason.LOW_CONFIDENCE)


def test_no_implicit_argmax_and_confidence_need_not_match_selected_probability():
    scale = ScoreScale(['low', 'high'])
    # Ordinal 0 while "high" carries most of the mass; confidence is not 100000.
    result = scale.select(
        ScoreAnswer(0, {'low': 100_000, 'high': 900_000}, 800_000), threshold=800_000,
    )
    assert result == ScoreResult(0, 'low', 800_000)


def test_snapshot_owns_levels_without_mutating_inputs_or_callbacks():
    levels = ['low', 'high']
    scale = ScoreScale(levels)
    levels[1] = 'changed'
    exported = scale.levels
    assert exported == ('low', 'high')
    with pytest.raises(TypeError):
        exported[0] = 'also changed'  # type: ignore[index]
    from dataclasses import FrozenInstanceError
    with pytest.raises(FrozenInstanceError):
        scale._levels = ('changed', 'again')  # type: ignore[misc]
    answer_map = {'low': 250_000, 'high': 750_000}
    answer = ScoreAnswer(1, answer_map, 900_000)
    result = scale.select(answer, threshold=900_000)
    answer_map['high'] = -1
    assert result == ScoreResult(1, 'high', 900_000)
    assert scale.select(ScoreAnswer(1, answer_map, 900_000), threshold=0) == Escalation(
        EscalationReason.INVALID_ANSWER,
    )


@pytest.mark.parametrize('answer,reason', [
    (RuntimeError('backend failed'), EscalationReason.BACKEND_ERROR),
    (None, EscalationReason.INVALID_ANSWER),
    ({'score': 1, 'confidence': 1_000_000}, EscalationReason.INVALID_ANSWER),
    (ScoreAnswer(1, None, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ScoreAnswer(1, {'low': 1_000_000}, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ScoreAnswer(1, {'low': 1_000_000, 'high': 0, 'other': 0}, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ScoreAnswer(1, {'low': 250_000, 'other': 750_000}, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ScoreAnswer(1, {'low': 900_000, 'high': 0}, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ScoreAnswer(1, {'low': 900_000, 'high': 200_000}, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ScoreAnswer(1, {'low': 0, 'high': 0}, 1_000_000), EscalationReason.INVALID_ANSWER),
])
def test_malformed_backend_and_distribution_only_escalate(answer, reason):
    scale = ScoreScale(['low', 'high'])
    assert scale.select(answer, threshold=800_000) == Escalation(reason)


def test_custom_containers_refused_without_invoking_methods():
    from collections.abc import Mapping

    calls = []

    class ActiveMapping(Mapping):
        def __iter__(self):
            calls.append('iter')
            raise RuntimeError('backend data must not run code')

        def __len__(self):
            calls.append('len')
            return 2

        def __getitem__(self, key):
            calls.append('get')
            return 500_000

    class ActiveDict(dict):
        def copy(self):
            calls.append('copy')
            raise RuntimeError('must not copy subclass')

    class ActiveList(list):
        def __iter__(self):
            calls.append('list iter')
            raise RuntimeError('must not iterate subclass')

    class ActiveTuple(tuple):
        def __iter__(self):
            calls.append('tuple iter')
            raise RuntimeError('must not iterate subclass')

    class ActiveStr(str):
        def encode(self, *args, **kwargs):
            calls.append('encode')
            raise RuntimeError('must not encode subclass')

    scale = ScoreScale(['low', 'high'])
    for distribution in [ActiveMapping(), ActiveDict(low=500_000, high=500_000)]:
        answer = ScoreAnswer(0, distribution, 1_000_000)
        assert scale.select(answer, threshold=0) == Escalation(EscalationReason.INVALID_ANSWER)
    for levels in [ActiveList(['low', 'high']), ActiveTuple(('low', 'high')),
                   ['low', ActiveStr('high')]]:
        with pytest.raises(ValueError):
            ScoreScale(levels)
    assert calls == []


def test_score_md_recorded_answer_example():
    from pathlib import Path
    docs = (Path(__file__).parents[1] / 'SCORE.md').read_text()
    example = docs.split('```python\n', 1)[1].split('```', 1)[0]
    exec(compile(example, 'SCORE.md score example', 'exec'), {})

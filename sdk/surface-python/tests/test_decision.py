"""Local-only acceptance for caller-owned menus and recorded decisions."""
import pytest

from coglet_surface import (
    ChoiceAnswer, Escalation, EscalationReason, LegalMenu, NoulAnswer,
    MAX_COMPOSITE_COMPONENTS, MAX_COMPOSITE_WEIGHT, NoulScore, composite_noul,
    NoulDecision, Selected, probability_millionths, route_noul,
)


@pytest.mark.parametrize('size,valid', [(1, False), (2, True), (255, True), (256, False)])
def test_menu_sizes(size, valid):
    entries = [(str(i), object()) for i in range(size)]
    if valid:
        menu = LegalMenu(entries)
        assert menu.labels == tuple(str(i) for i in range(size))
        probabilities = {label: 0 for label in menu.labels}
        probabilities['0'] = 1_000_000
        result = menu.select(ChoiceAnswer('0', probabilities, 1_000_000), threshold=0)
        assert isinstance(result, Selected)
        assert result.candidate is entries[0][1]
    else:
        with pytest.raises(ValueError):
            LegalMenu(entries)


@pytest.mark.parametrize('entries', [[], [('a', 1), ('a', 2)], [('', 1), ('b', 2)],
                                    [(1, 1), ('b', 2)], [('a', 1), ('b',)],
                                    [('a' * 1025, 1), ('b', 2)],
                                    [('é' * 513, 1), ('b', 2)],
                                    [('\ud800', 1), ('b', 2)]])
def test_empty_duplicate_and_invalid_labels_rejected(entries):
    with pytest.raises(ValueError):
        LegalMenu(entries)


def test_label_utf8_boundary():
    assert LegalMenu([('é' * 512, 1), ('b', 2)]).labels[0] == 'é' * 512


@pytest.mark.parametrize('value', [0, 1, 999_999, 1_000_000])
def test_integer_millionths_bounds(value):
    assert probability_millionths(value) == value


@pytest.mark.parametrize('value', [-1, 1_000_001, True, False, 0.0, 1.0,
                                 float('nan'), float('inf'), '1000000', None])
def test_invalid_probability_and_threshold_rejected(value):
    with pytest.raises(ValueError):
        probability_millionths(value)
    menu = LegalMenu([('a', 1), ('b', 2)])
    with pytest.raises(ValueError):
        menu.select(None, threshold=value)
    with pytest.raises(ValueError):
        route_noul(None, threshold=value)
    assert menu.select(ChoiceAnswer('a', {'a': 1_000_000, 'b': 0}, value), threshold=0) == Escalation(EscalationReason.INVALID_ANSWER)
    assert menu.select(ChoiceAnswer('a', {'a': value, 'b': 0}, 1_000_000), threshold=0) == Escalation(EscalationReason.INVALID_ANSWER)
    assert route_noul(NoulAnswer(value), threshold=0) == Escalation(EscalationReason.INVALID_ANSWER)


@pytest.mark.parametrize('confidence,selected', [(799_999, False), (800_000, True), (800_001, True)])
def test_choice_threshold_minus_equal_plus(confidence, selected):
    menu = LegalMenu([('a', object()), ('b', object())])
    result = menu.select(ChoiceAnswer('a', {'a': 600_000, 'b': 400_000}, confidence), threshold=800_000)
    assert isinstance(result, Selected) == selected
    if not selected:
        assert result == Escalation(EscalationReason.LOW_CONFIDENCE)


def test_exact_caller_owned_candidate_and_snapshot_without_callbacks():
    calls = []

    def native_action():
        calls.append('effect')
        raise AssertionError('must not execute')

    candidate = {'execute': native_action}
    entries = [('a', candidate), ('b', native_action)]
    menu = LegalMenu(entries)
    entries.clear()
    for label, expected in [('a', candidate), ('b', native_action)]:
        result = menu.select(ChoiceAnswer(label, {'a': 500_000, 'b': 500_000}, 1_000_000), threshold=1_000_000)
        assert result.candidate is expected
        assert result.label == label
    assert calls == []


@pytest.mark.parametrize('answer,reason', [
    (ChoiceAnswer('other', {'a': 1_000_000, 'b': 0}, 1_000_000), EscalationReason.UNOFFERED_CHOICE),
    (RuntimeError('backend failed'), EscalationReason.BACKEND_ERROR),
    (None, EscalationReason.INVALID_ANSWER),
    ({'choice': 'a', 'confidence': 1_000_000}, EscalationReason.INVALID_ANSWER),
    (NoulAnswer(1_000_000), EscalationReason.INVALID_ANSWER),
    (ChoiceAnswer([], {'a': 1_000_000, 'b': 0}, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ChoiceAnswer('a', None, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ChoiceAnswer('a', {'a': 1_000_000}, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ChoiceAnswer('a', {'a': 1_000_000, 'b': 0, 'c': 0}, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ChoiceAnswer('a', {'a': 900_000, 'b': 0}, 1_000_000), EscalationReason.INVALID_ANSWER),
    (ChoiceAnswer('a', {'a': 900_000, 'b': 200_000}, 1_000_000), EscalationReason.INVALID_ANSWER),
])
def test_unoffered_malformed_backend_only_escalates(answer, reason):
    menu = LegalMenu([('a', object()), ('b', object())])
    assert menu.select(answer, threshold=800_000) == Escalation(reason)


@pytest.mark.parametrize('p_true,value', [(0, False), (1, False), (999_999, True), (1_000_000, True)])
def test_confident_false_noul_is_not_approval(p_true, value):
    result = route_noul(NoulAnswer(p_true), threshold=900_000)
    assert result == NoulDecision(value, max(p_true, 1_000_000 - p_true))
    assert result.value is value


@pytest.mark.parametrize('p_true,confident', [(799_999, False), (800_000, True), (800_001, True),
                                           (200_001, False), (200_000, True), (199_999, True)])
def test_noul_threshold_minus_equal_plus(p_true, confident):
    result = route_noul(NoulAnswer(p_true), threshold=800_000)
    assert isinstance(result, NoulDecision) == confident
    if not confident:
        assert result == Escalation(EscalationReason.LOW_CONFIDENCE)


def test_noul_tie_and_error_escalate():
    assert route_noul(NoulAnswer(500_000), threshold=0) == Escalation(EscalationReason.LOW_CONFIDENCE)
    assert route_noul(Exception(), threshold=0) == Escalation(EscalationReason.BACKEND_ERROR)
    assert route_noul(True, threshold=0) == Escalation(EscalationReason.INVALID_ANSWER)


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

    menu = LegalMenu([('a', 1), ('b', 2)])
    for distribution in [ActiveMapping(), ActiveDict(a=500_000, b=500_000)]:
        answer = ChoiceAnswer('a', distribution, 1_000_000)
        assert menu.select(answer, threshold=0) == Escalation(EscalationReason.INVALID_ANSWER)
    for entries in [ActiveList([('a', 1), ('b', 2)]),
                    [ActiveList(['a', 1]), ('b', 2)]]:
        with pytest.raises(ValueError):
            LegalMenu(entries)
    assert calls == []


def test_composite_weighted_mean_and_independent_permutations():
    from itertools import permutations
    weights = [('a', 1), ('b', 7), ('c', 3)]
    answers = [('a', NoulAnswer(1)), ('b', NoulAnswer(999_999)), ('c', NoulAnswer(500_000))]
    for w in permutations(weights):
        for a in permutations(answers):
            assert composite_noul(dict(w), dict(a)) == NoulScore(772_727)
    assert composite_noul({'useful': 3, 'safe': 1}, {
        'safe': NoulAnswer(1_000_000), 'useful': NoulAnswer(800_000),
    }) == NoulScore(850_000)


@pytest.mark.parametrize('weight,expected', [(49, 0), (50, 1), (51, 1)])
@pytest.mark.parametrize('base', [0, 999_999])
def test_composite_rounds_once_nearest_half_up(weight, expected, base):
    assert composite_noul({'a': weight, 'b': 100 - weight}, {
        'a': NoulAnswer(base + 1), 'b': NoulAnswer(base),
    }) == NoulScore(base + expected)
    assert composite_noul({'a': 1, 'b': 1, 'c': 1}, {
        'a': NoulAnswer(1), 'b': NoulAnswer(1), 'c': NoulAnswer(0),
    }) == NoulScore(1)  # Per-term rounding would incorrectly yield zero.


def test_composite_matches_exact_rational_reference_and_bounds():
    from fractions import Fraction
    from decimal import localcontext, Inexact, Rounded
    with localcontext() as context:
        context.prec = 1
        context.traps[Inexact] = context.traps[Rounded] = True
        for a in range(1, 16):
            for b in range(1, 16):
                for p in [0, 1, 2, 499_999, 500_000, 999_999, 1_000_000]:
                    q = 1_000_000 - p
                    exact = Fraction(a * p + b * q, a + b)
                    expected = (exact + Fraction(1, 2)).numerator // (exact + Fraction(1, 2)).denominator
                    score = composite_noul({'a': a, 'b': b}, {'b': NoulAnswer(q), 'a': NoulAnswer(p)})
                    assert isinstance(score, NoulScore)
                    assert score == NoulScore(expected)
                    assert min(p, q) <= score.millionths <= max(p, q)
                    assert composite_noul({'a': a * 13, 'b': b * 13}, {
                        'a': NoulAnswer(p), 'b': NoulAnswer(q),
                    }) == score


@pytest.mark.parametrize('p', [0, 1, 500_000, 999_999, 1_000_000])
def test_composite_maximum_resources_and_single_component(p):
    assert composite_noul({'a': MAX_COMPOSITE_WEIGHT}, {'a': NoulAnswer(p)}) == NoulScore(p)
    weights = {str(i): MAX_COMPOSITE_WEIGHT for i in range(MAX_COMPOSITE_COMPONENTS)}
    answers = {name: NoulAnswer(p) for name in weights}
    assert composite_noul(weights, answers) == NoulScore(p)
    assert sum(weights.values()) * 1_000_000 > 2**64


@pytest.mark.parametrize('weight', [0, -1, MAX_COMPOSITE_WEIGHT + 1, 10**1000,
                                   True, False, 1.0, float('nan'), float('inf'), '1', None])
def test_composite_invalid_weights_never_score(weight):
    with pytest.raises(ValueError):
        composite_noul({'a': weight}, {'a': NoulAnswer(1_000_000)})


@pytest.mark.parametrize('weights', [None, [], [('a', 1)], {}, {'a': 0, 'b': 0},
                                    {str(i): 1 for i in range(256)},
                                    {'': 1}, {1: 1}, {'é' * 513: 1}, {'x' * 1025: 1}, {'\ud800': 1}])
def test_composite_configuration_bounds(weights):
    with pytest.raises(ValueError):
        composite_noul(weights, Exception())


def test_composite_names_are_exact_bounded_utf8_and_no_normalization():
    name = 'é' * 512
    assert composite_noul({name: 1}, {name: NoulAnswer(123)}) == NoulScore(123)
    for weights, answers in [({'A': 1}, {'a': NoulAnswer(1)}),
                              ({'é': 1}, {'e\u0301': NoulAnswer(1)})]:
        assert composite_noul(weights, answers) == Escalation(EscalationReason.INVALID_ANSWER)


@pytest.mark.parametrize('answers', [None, [], [('a', NoulAnswer(1))], {},
                                    {'a': NoulAnswer(1), 'b': NoulAnswer(1)},
                                    {'b': NoulAnswer(1)}, {1: NoulAnswer(1)},
                                    {'a': None}, {'a': 1}, {'a': {'noul': 1}},
                                    {'a': NoulDecision(True, 1_000_000)},
                                    {'a': ChoiceAnswer('a', {'a': 1_000_000}, 1_000_000)}])
def test_composite_malformed_answers_refuse_without_score(answers):
    assert composite_noul({'a': 1}, answers) == Escalation(EscalationReason.INVALID_ANSWER)


@pytest.mark.parametrize('p', [-1, 1_000_001, 10**1000, True, False, 0.0, 1.0,
                             float('nan'), float('inf'), '1', None])
def test_composite_invalid_component_probability_refuses(p):
    assert composite_noul({'a': 1}, {'a': NoulAnswer(p)}) == Escalation(EscalationReason.INVALID_ANSWER)


def test_composite_failed_component_is_not_omitted_or_renormalized():
    from itertools import permutations
    class PrivateFailure(Exception):
        def __str__(self):
            raise AssertionError('must not inspect backend text')
    failure = PrivateFailure()
    weights = {'a': MAX_COMPOSITE_WEIGHT, 'b': 1}
    assert composite_noul(weights, failure) == Escalation(EscalationReason.BACKEND_ERROR)
    for items in permutations([('a', NoulAnswer(1_000_000)), ('b', failure)]):
        result = composite_noul(weights, dict(items))
        assert result == Escalation(EscalationReason.BACKEND_ERROR)
        assert not hasattr(result, 'millionths')
    for items in permutations([('a', NoulAnswer(True)), ('b', failure)]):
        assert composite_noul(weights, dict(items)) == Escalation(EscalationReason.INVALID_ANSWER)


def test_composite_refuses_active_subclasses_without_callbacks():
    from collections.abc import Mapping
    class ActiveDict(dict):
        def copy(self):
            raise AssertionError('must not invoke copy')
        def __len__(self):
            raise AssertionError('must not invoke len')
    class ActiveMapping(Mapping):
        def __len__(self):
            raise AssertionError('must not invoke len')
        def __iter__(self):
            raise AssertionError('must not invoke iter')
        def __getitem__(self, key):
            raise AssertionError('must not invoke get')
    class ActiveInt(int):
        def __mul__(self, other):
            raise AssertionError('must not multiply')
    class ActiveName(str):
        def encode(self, encoding='utf-8', errors='strict'):
            raise AssertionError('must not encode')
    class ActiveAnswer(NoulAnswer):
        pass
    def effect():
        raise AssertionError('must not call provider/effect')
    for container in [ActiveDict(a=1), ActiveMapping()]:
        with pytest.raises(ValueError):
            composite_noul(container, {'a': NoulAnswer(1)})
        assert composite_noul({'a': 1}, container) == Escalation(EscalationReason.INVALID_ANSWER)
    for weight in [ActiveInt(1), effect]:
        with pytest.raises(ValueError):
            composite_noul({'a': weight}, {'a': NoulAnswer(1)})
    with pytest.raises(ValueError):
        composite_noul({ActiveName('a'): 1}, {'a': NoulAnswer(1)})
    for answer in [ActiveAnswer(1), NoulAnswer(ActiveInt(1)), effect, NoulAnswer(effect)]:
        assert composite_noul({'a': 1}, {'a': answer}) == Escalation(EscalationReason.INVALID_ANSWER)
    assert composite_noul({'a': 1}, {ActiveName('a'): NoulAnswer(1)}) == Escalation(EscalationReason.INVALID_ANSWER)


def test_readme_recorded_answer_example():
    # Execute the actual self-contained README block, not a second copy.
    from pathlib import Path
    readme = (Path(__file__).parents[1] / 'README.md').read_text()
    section = readme.split('## Local decision utilities', 1)[1]
    example = section.split('```python\n', 1)[1].split('```', 1)[0]
    exec(compile(example, 'README.md decision example', 'exec'), {})
    composite_example = section.split('### Weighted atomic Noul composites', 1)[1].split('```python\n', 1)[1].split('```', 1)[0]
    exec(compile(composite_example, 'README.md composite example', 'exec'), {})

"""Fixed surface vectors and bounded Python refusal/ownership regressions."""
from copy import deepcopy
from dataclasses import FrozenInstanceError
from itertools import permutations

import pytest

from coglet_surface.composite_score import (
    CompositeScore, CompositeScoreComponent as Component, MAX_COMPONENTS, MAX_WEIGHT,
)
from coglet_surface.decision import (
    Escalation, EscalationReason as Reason, NoulAnswer, NoulScore, route_noul,
    composite_noul,
)


def scorer(*terms):
    return CompositeScore([Component(name, weight, 0) for name, weight in terms])


def values(*pairs):
    return [(name, NoulAnswer(p)) for name, p in pairs]


def refused(result, reason=Reason.INVALID_ANSWER):
    assert result == Escalation(reason)


@pytest.mark.parametrize('terms,answers,expected', [
    ([('a', 2), ('b', 3)], [('a', 333333), ('b', 666667)], 533333),
    ([('a', 1), ('b', 2)], [('a', 0), ('b', 1)], 0),
    ([('a', 1), ('b', 1)], [('a', 0), ('b', 1)], 0),
    ([('é', 1), ('e\u0301', 2)], [('é', 0), ('e\u0301', 1000000)], 666666),
    ([('a', 3), ('b', 5), ('c', 7)],
     [('c', 123456), ('a', 999999), ('b', 654321)], 475719),
])
def test_cross_language_floor_vectors_and_order(terms, answers, expected):
    # Go/Swift floor after the sum. decision-core/Python composite_noul use
    # nearest-half-up instead; that public behavior must remain unchanged.
    for config in permutations(terms):
        for recorded in permutations(answers):
            assert scorer(*config).score(values(*recorded)) == NoulScore(expected)


def test_existing_nearest_rounding_is_not_changed():
    assert composite_noul({'a': 1, 'b': 2}, dict(values(('a', 0), ('b', 1)))) == NoulScore(1)
    assert scorer(('a', 1), ('b', 2)).score(values(('a', 0), ('b', 1))) == NoulScore(0)


@pytest.mark.parametrize('p', [0, 1, 500000, 999999, 1000000])
def test_independent_probabilities_not_distribution(p):
    assert scorer(('a', 2), ('b', 3)).score(values(('a', p), ('b', p))) == NoulScore(p)


def test_explicit_confidence_threshold_and_tie_classification():
    s = CompositeScore([Component('a', 1, 800000), Component('b', 1, 800000)])
    assert s.score(values(('a', 800000), ('b', 200000))) == NoulScore(500000)
    refused(s.score(values(('a', 799999), ('b', 200000))), Reason.LOW_CONFIDENCE)
    refused(s.score(values(('a', 500000), ('b', 200000))), Reason.LOW_CONFIDENCE)
    # The mean is P(true), not a majority vote or an execution authorization.
    tied = s.score(values(('a', 800000), ('b', 200000)))
    refused(route_noul(NoulAnswer(tied.millionths), threshold=0), Reason.LOW_CONFIDENCE)
    # Explicitly permitting uncertainty in composition does not classify it.
    assert scorer(('a', 1)).score(values(('a', 500000))) == NoulScore(500000)


def test_whole_batch_error_precedence_and_no_failed_candidate_default():
    s = CompositeScore([Component('a', 1, 900000), Component('b', 1, 0), Component('c', 1, 0)])
    for rows in permutations([('a', NoulAnswer(600000)), ('b', RuntimeError('private')),
                              ('c', NoulAnswer(True))]):
        refused(s.score(rows))
    for rows in permutations([('a', NoulAnswer(600000)), ('b', RuntimeError('private')),
                              ('c', NoulAnswer(0))]):
        refused(s.score(rows), Reason.BACKEND_ERROR)
    refused(s.score(RuntimeError('private')), Reason.BACKEND_ERROR)
    # Zero thresholds and zero probabilities do not skip validation of later rows.
    refused(scorer(('a', 1), ('b', 1)).score(values(('a', 0), ('b', float('nan')))))


@pytest.mark.parametrize('bad', [True, False, -1, 1000001, 0.0, float('nan'), float('inf'), None, '1'])
def test_probability_type_and_range(bad):
    refused(scorer(('a', 1)).score(values(('a', bad))))


@pytest.mark.parametrize('bad', ['', '\ud800', 'a' * 1025, 'é' * 513, None, True, 1, []])
def test_invalid_ids(bad):
    with pytest.raises(ValueError):
        scorer((bad, 1))
    refused(scorer(('a', 1)).score([(bad, NoulAnswer(0))]))


def test_exact_utf8_identity_byte_limit_and_duplicates():
    for name in ['a' * 1024, 'é' * 512, '\x00', '😀' * 256]:
        assert scorer((name, 1)).score(values((name, 7))) == NoulScore(7)
    names = ['é', 'e\u0301', 'A', 'a', ' a', 'a ']
    s = scorer(*[(name, 1) for name in names])
    assert s.score(values(*[(name, 6) for name in names])) == NoulScore(6)
    with pytest.raises(ValueError):
        scorer(('é', 1), ('é', 2))
    refused(scorer(('é', 1)).score(values(('e\u0301', 1))))
    refused(scorer(('a', 1), ('b', 1)).score(values(('a', 1), ('a', 2))))


@pytest.mark.parametrize('bad', [[], {}, None, (), [('a', NoulAnswer(0))],
    [('a', NoulAnswer(0)), ('c', NoulAnswer(0))],
    [('a', NoulAnswer(0)), ('b', NoulAnswer(0)), ('c', NoulAnswer(0))],
    [('a',), ('b', NoulAnswer(0))], [('a', None), ('b', NoulAnswer(0))]])
def test_exact_coverage_and_malformed_answer(bad):
    refused(scorer(('a', 1), ('b', 1)).score(bad))


@pytest.mark.parametrize('bad', [True, 0, -1, MAX_WEIGHT + 1, 1.0, float('nan'), None])
def test_weight_configuration(bad):
    with pytest.raises(ValueError):
        scorer(('a', bad))


@pytest.mark.parametrize('bad', [True, -1, 1000001, 0.0, float('nan'), None])
def test_threshold_configuration(bad):
    with pytest.raises(ValueError):
        CompositeScore([Component('a', 1, bad)])


def test_cardinality_and_configuration_records():
    for count in [1, MAX_COMPONENTS]:
        terms = [(str(i), 1) for i in range(count)]
        assert scorer(*terms).score(values(*[(name, 1000000) for name, _ in terms])) == NoulScore(1000000)
    for bad in [[], [Component(str(i), 1, 0) for i in range(256)], {}, None,
                [('a', 1, 0)], [None]]:
        with pytest.raises(ValueError):
            CompositeScore(bad)
    # Empty configuration is refused before any answer, including zero-size input.
    with pytest.raises(ValueError):
        scorer()


def test_int64_maximum_products_sums_and_overflow():
    s = scorer(('a', MAX_WEIGHT))
    assert s.score(values(('a', 0))) == NoulScore(0)
    assert s.score(values(('a', 1))) == NoulScore(1)
    refused(s.score(values(('a', 2))))
    with pytest.raises(ValueError):
        scorer(('a', MAX_WEIGHT), ('b', 1))
    half = MAX_WEIGHT // 2
    s = scorer(('a', half), ('b', half))
    assert s.score(values(('a', 1), ('b', 1))) == NoulScore(1)
    refused(s.score(values(('a', 2), ('b', 2))))
    limit = MAX_WEIGHT // 1000000
    assert scorer(('a', limit)).score(values(('a', 1000000))) == NoulScore(1000000)
    refused(scorer(('a', limit + 1)).score(values(('a', 1000000))))
    # Maximum batch, at shared Go/Swift safe weight range, is still checked.
    terms = [(str(i), limit) for i in range(255)]
    refused(scorer(*terms).score(values(*[(name, 1000000) for name, _ in terms])))


def test_snapshot_no_mutation_and_repeatability():
    config = [Component('a', 2, 0), Component('b', 3, 0)]
    original = deepcopy(config)
    s = CompositeScore(config)
    config[0] = Component('other', 100, 0)
    assert s.components == tuple(original)
    answers = values(('a', 333333), ('b', 666667))
    before = deepcopy(answers)
    for _ in range(3):
        assert s.score(answers) == NoulScore(533333)
    assert answers == before
    answers[1] = ('b', NoulAnswer(True))
    bad_before = deepcopy(answers)
    refused(s.score(answers))
    assert answers == bad_before
    with pytest.raises(FrozenInstanceError):
        s._total_weight = 0


def test_custom_containers_and_subclasses_are_not_called():
    class Trap(list):
        def __len__(self):
            raise AssertionError('called custom container')
        def __iter__(self):
            raise AssertionError('called custom container')
    class Number(int):
        pass
    class Label(str):
        pass
    with pytest.raises(ValueError):
        CompositeScore(Trap())
    s = scorer(('a', 1))
    refused(s.score(Trap()))
    refused(s.score([Trap()]))
    refused(s.score(values(('a', Number(0)))))
    refused(s.score(values((Label('a'), 0))))

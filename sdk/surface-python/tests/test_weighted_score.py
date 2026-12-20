"""Offline exact-rational vectors portable to Go math/big.Rat and Rust ratios.

No providers/network. This module is intentionally separate from Noul scoring.
"""
from dataclasses import FrozenInstanceError
from decimal import localcontext
from fractions import Fraction
import itertools

import pytest

from coglet_surface.decision import Escalation, EscalationReason
from coglet_surface.score import ScoreAnswer, ScoreScale
from coglet_surface.weighted_score import (
    Direction, MAX_CELLS, RankedScore, ScoreCriterion, TiePolicy, WeightedScore,
    WeightedScoreResult,
)


def criterion(q='quality', n=3, weight=1, direction=Direction.HIGHER_IS_BETTER, threshold=800000):
    return ScoreCriterion(q, ScoreScale([str(i) for i in range(n)]), weight, direction, threshold)


def answer(ordinal, n=3, confidence=800000):
    # Deliberately not argmax-selected: normalization uses the recorded ordinal.
    return ScoreAnswer(ordinal, {str(i): 1000000 if i == 0 else 0 for i in range(n)}, confidence)


def rows(a=2, b=0):
    return [('a', [('quality', answer(a))]), ('b', [('quality', answer(b))])]


def compose(criteria=None, candidates=None, tie_policy=TiePolicy.ABSTAIN):
    return WeightedScore(criteria if criteria is not None else [criterion()],
                         candidates if candidates is not None else ['a', 'b'], tie_policy=tie_policy)


def refusal(result, reason):
    assert result == Escalation(reason)
    assert not hasattr(result, 'winner') and not hasattr(result, 'ranking')


def test_normalization_and_recorded_ordinal_not_distribution_argmax():
    assert compose().aggregate(rows()) == WeightedScoreResult(
        (RankedScore('a', Fraction(1)), RankedScore('b', Fraction(0))), ('a',), 'a')


# Language-neutral tuples: (level counts, weights, ordinals, lower-better flags,
# exact numerator, exact denominator). Fractions must NOT round to millionths.
EXACT_VECTORS = [
    ((4, 5), (2, 3), (1, 3), (False, False), 7, 12),
    ((4, 5), (2, 3), (1, 3), (False, True), 17, 60),
    ((255, 254), (1000000, 999999), (253, 1), (False, False), 2921045443, 5841997079),
    ((3, 2), (1, 1), (1, 1), (False, False), 3, 4),
    ((2, 255), (1, 1000000), (0, 254), (True, True), 1, 1000001),
]


@pytest.mark.parametrize('ns,weights,ordinals,lower,num,den', EXACT_VECTORS)
def test_cross_language_exact_rational_vectors(ns, weights, ordinals, lower, num, den):
    criteria = [criterion(str(i), n, w, Direction.LOWER_IS_BETTER if lo else Direction.HIGHER_IS_BETTER)
                for i, (n, w, lo) in enumerate(zip(ns, weights, lower))]
    values = [(str(i), answer(o, n)) for i, (o, n) in enumerate(zip(ordinals, ns))]
    result = compose(criteria).aggregate([('a', values), ('b', values)])
    assert result.ranking[0].value == Fraction(num, den)
    assert result.tied == ('a', 'b') and result.winner is None


def test_explicit_ties_declaration_order_and_exact_threshold():
    assert compose().aggregate(rows(1, 1)).winner is None
    result = compose(candidates=['b', 'a'], tie_policy=TiePolicy.FIRST_DECLARED).aggregate(rows(1, 1))
    assert result.tied == ('b', 'a') and result.winner == 'b'
    assert compose().aggregate(rows()).winner == 'a'  # equality with threshold accepted


def test_permutation_invariance_and_weight_scaling():
    cs = [criterion('x', 4, 2), criterion('y', 5, 3)]
    av = [('x', answer(1, 4)), ('y', answer(3, 5))]
    bv = [('x', answer(2, 4)), ('y', answer(0, 5))]
    expected = compose(cs).aggregate([('a', av), ('b', bv)])
    assert expected.winner == 'a'
    for criteria, a_values, b_values, reverse in itertools.product(
            itertools.permutations(cs), itertools.permutations(av), itertools.permutations(bv), (False, True)):
        data = [('a', a_values), ('b', b_values)]
        assert compose(criteria).aggregate(data[::-1] if reverse else data) == expected
    scaled = [criterion('x', 4, 2000), criterion('y', 5, 3000)]
    with localcontext() as ctx:
        ctx.prec = 1
        assert compose(scaled).aggregate([('a', av), ('b', bv)]) == expected


@pytest.mark.parametrize('bad', [True, False, 0, -1, 1000001, 1.0, Fraction(1), '1', None])
def test_invalid_weights(bad):
    with pytest.raises(ValueError):
        compose([criterion(weight=bad)])


@pytest.mark.parametrize('bad', ['', 1, True, None, '\ud800', 'x' * 1025, 'é' * 513])
def test_invalid_ids(bad):
    with pytest.raises(ValueError):
        compose(candidates=['a', bad])
    with pytest.raises(ValueError):
        compose([criterion(bad)])


def test_unicode_exact_identity_limits_and_snapshot():
    ids = ['é', 'e\u0301']
    cs = [criterion('q' * 1024)]
    model = compose(cs, ids)
    ids.reverse()
    cs.clear()
    data = [(s, [('q' * 1024, answer(1))]) for s in ids]
    assert model.aggregate(data).tied == ('é', 'e\u0301')
    with pytest.raises(FrozenInstanceError):
        model._candidate_ids = ('other', 'ids')


@pytest.mark.parametrize('criteria,candidates', [([], ['a', 'b']), ([criterion()] * 65, ['a', 'b']),
    ([criterion(), criterion()], ['a', 'b']), ([criterion()], ['a', 'a']),
    ([criterion()], ['a']), ([criterion()], [str(i) for i in range(256)]),
    ((criterion() for _ in range(2)), ['a', 'b']), ([None], ['a', 'b']),
    ([criterion(str(i)) for i in range(17)], [str(i) for i in range(241)])])
def test_config_cardinality_duplicates_and_cell_limit(criteria, candidates):
    with pytest.raises(ValueError):
        compose(criteria, candidates)


def test_exact_resource_boundaries():
    cs = [criterion(str(i), 2, 1000000) for i in range(64)]
    ids = [str(i) for i in range(64)]
    assert len(cs) * len(ids) == MAX_CELLS
    data = [(c, [(q.question_id, answer(1, 2)) for q in cs]) for c in ids]
    result = compose(cs, ids).aggregate(data)
    assert len(result.ranking) == 64 and len(result.tied) == 64 and result.winner is None
    assert len(compose([criterion()], [str(i) for i in range(255)])._candidate_ids) == 255


@pytest.mark.parametrize('field,bad', [('scale', None), ('scale', ['a', 'b']),
    ('direction', True), ('direction', 'higher_is_better'), ('threshold', True),
    ('threshold', -1), ('threshold', 1000001), ('threshold', .8)])
def test_other_config_validation(field, bad):
    args = dict(question_id='quality', scale=ScoreScale(['0', '1', '2']), weight=1,
                direction=Direction.HIGHER_IS_BETTER, threshold=800000)
    args[field] = bad
    with pytest.raises(ValueError):
        compose([ScoreCriterion(**args)])


@pytest.mark.parametrize('bad', [None, True, 'abstain', 0])
def test_explicit_tie_policy_required(bad):
    with pytest.raises(ValueError):
        compose(tie_policy=bad)
    with pytest.raises(TypeError):
        WeightedScore([criterion()], ['a', 'b'])


@pytest.mark.parametrize('data', [None, {}, [], rows() + rows(), [('a', [])],
    [('a', [('quality', answer(2))]), ('a', [('quality', answer(0))])],
    [('a', [('quality', answer(2))]), ('b', [('missing', answer(0))])],
    [('a', [('quality', answer(2)), ('quality', answer(2))]), ('b', [('quality', answer(0))])],
    [('a', [('quality', answer(2))]), (True, [('quality', answer(0))])],
    [('a', [('quality', answer(2))]), ('b', [(True, answer(0))])],
    [('a', [('quality', answer(2))]), ('b', [('quality',)])],
    [('a', [('quality', answer(2))]), ('b', [('quality', answer(0))], 'extra')],
])
def test_missing_duplicate_unknown_questions_and_malformed_structure(data):
    refusal(compose().aggregate(data), EscalationReason.INVALID_ANSWER)


@pytest.mark.parametrize('bad', [None, {}, True, 1,
    ScoreAnswer(True, {'0': 1000000, '1': 0, '2': 0}, 900000),
    ScoreAnswer(-1, {'0': 1000000, '1': 0, '2': 0}, 900000),
    ScoreAnswer(3, {'0': 1000000, '1': 0, '2': 0}, 900000),
    ScoreAnswer(0, {'0': 1000000, '1': 0}, 900000),
    ScoreAnswer(0, {'0': 1000000, '1': False, '2': 0}, 900000),
    ScoreAnswer(0, {'0': 1000000, '1': 1, '2': 0}, 900000),
    ScoreAnswer(0, {'0': 1000000, '1': 0, '2': 0}, True),
    ScoreAnswer(0, [('0', 1000000)], 900000)])
def test_full_validation_of_losing_candidate(bad):
    data = rows()
    data[1] = ('b', [('quality', bad)])
    refusal(compose().aggregate(data), EscalationReason.INVALID_ANSWER)


def test_no_winner_on_backend_failure_low_confidence_and_order_independent_precedence():
    refusal(compose().aggregate(RuntimeError('never inspected')), EscalationReason.BACKEND_ERROR)
    for bad, reason in [(RuntimeError(), EscalationReason.BACKEND_ERROR),
                        (answer(0, confidence=799999), EscalationReason.LOW_CONFIDENCE)]:
        refusal(compose().aggregate([('a', [('quality', answer(2))]), ('b', [('quality', bad)])]), reason)
    cs = [criterion('x'), criterion('y')]
    data = [('a', [('x', RuntimeError()), ('y', answer(0, confidence=0))]),
            ('b', [('x', None), ('y', answer(2))])]
    for permutation in itertools.permutations(cs):
        refusal(compose(permutation).aggregate(data), EscalationReason.INVALID_ANSWER)


def test_extreme_confidence_and_no_callable_execution():
    called = []
    def callback():
        called.append(True)
    refusal(compose().aggregate([('a', [('quality', callback)]), ('b', [('quality', answer(0))])]),
            EscalationReason.INVALID_ANSWER)
    assert called == []
    zero = compose([criterion(threshold=0)]).aggregate([
        ('a', [('quality', answer(2, confidence=0))]), ('b', [('quality', answer(0, confidence=0))])])
    assert zero.winner == 'a'
    assert compose([criterion(threshold=1000000)]).aggregate([
        ('a', [('quality', answer(2, confidence=1000000))]),
        ('b', [('quality', answer(0, confidence=1000000))])]).winner == 'a'

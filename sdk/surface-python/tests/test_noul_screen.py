"""Local-only acceptance for caller-owned Noul screening.

Distinct from ``route_noul`` (max(P(true), P(false)) confidence) and from any
weighted composite owner. The helper recommends a downstream call iff raw
P(true) >= threshold; it never calls a model, grants authority, or runs effects.
"""
import pytest

from coglet_surface.decision import NoulAnswer, NoulDecision, route_noul
from coglet_surface.noul_screen import (
    ScreenFallback,
    ScreenProceed,
    ScreenSkip,
    screen_noul,
)


@pytest.mark.parametrize(
    'p_true,threshold,expected',
    [
        (799_999, 800_000, ScreenSkip(799_999)),
        (800_000, 800_000, ScreenProceed(800_000)),
        (800_001, 800_000, ScreenProceed(800_001)),
    ],
)
def test_inclusive_threshold_minus_equal_plus(p_true, threshold, expected):
    assert screen_noul(p_true, threshold=threshold) == expected


@pytest.mark.parametrize(
    'p_true,threshold,kind',
    [
        (0, 0, ScreenProceed),
        (0, 1, ScreenSkip),
        (1, 1, ScreenProceed),
        (1, 2, ScreenSkip),
        (999_999, 1_000_000, ScreenSkip),
        (1_000_000, 1_000_000, ScreenProceed),
        (1_000_000, 0, ScreenProceed),
        (0, 1_000_000, ScreenSkip),
    ],
)
def test_zero_and_one_millionths_boundaries(p_true, threshold, kind):
    result = screen_noul(p_true, threshold=threshold)
    assert isinstance(result, kind)
    assert result.p_true == p_true


@pytest.mark.parametrize('p_true', [0, 1, 50_000, 199_999, 200_000])
def test_confident_false_skips_instead_of_routing_certainty(p_true):
    """Low raw P(true) skips. route_noul would treat high 1-p as confident false."""
    result = screen_noul(p_true, threshold=800_000)
    assert result == ScreenSkip(p_true)
    routed = route_noul(NoulAnswer(p_true), threshold=800_000)
    if p_true <= 200_000:
        assert routed == NoulDecision(False, max(p_true, 1_000_000 - p_true))


def test_raw_p_true_not_max_p_and_one_minus_p():
    # max(200_000, 800_000) meets an 800_000 certainty bar; raw P(true) does not.
    assert screen_noul(200_000, threshold=800_000) == ScreenSkip(200_000)
    assert route_noul(NoulAnswer(200_000), threshold=800_000) == NoulDecision(False, 800_000)


@pytest.mark.parametrize(
    'p_true',
    [
        None,
        '800000',
        '0',
        '',
        {},
        [],
        object(),
        NoulAnswer(1_000_000),
        RuntimeError('backend failed'),
        800_000.0,
        0.0,
        1.0,
        True,
        False,
        float('nan'),
        float('inf'),
        float('-inf'),
        -1,
        1_000_001,
        2**64,
    ],
)
def test_unknown_invalid_p_true_falls_back_and_never_proceeds(p_true):
    result = screen_noul(p_true, threshold=0)
    assert result == ScreenFallback()
    assert not isinstance(result, ScreenProceed)


@pytest.mark.parametrize(
    'value',
    [-1, 1_000_001, True, False, 0.0, 1.0, float('nan'), float('inf'), '1000000', None],
)
def test_bool_nan_inf_and_out_of_range_threshold_refused(value):
    with pytest.raises(ValueError):
        screen_noul(1_000_000, threshold=value)


def test_deterministic_no_effect_and_no_callbacks():
    calls = []

    def expensive_call():
        calls.append('downstream')
        raise AssertionError('must not execute')

    class Explosive:
        def __int__(self):
            calls.append('int')
            raise AssertionError('must not coerce')

        def __index__(self):
            calls.append('index')
            raise AssertionError('must not coerce')

        def __bool__(self):
            calls.append('bool')
            raise AssertionError('must not coerce')

        def __gt__(self, other):
            calls.append('gt')
            raise AssertionError('must not compare')

        def __ge__(self, other):
            calls.append('ge')
            raise AssertionError('must not compare')

    proceed = screen_noul(900_000, threshold=800_000)
    skip = screen_noul(100_000, threshold=800_000)
    fallback = screen_noul(Explosive(), threshold=0)
    assert proceed == ScreenProceed(900_000)
    assert skip == ScreenSkip(100_000)
    assert fallback == ScreenFallback()
    assert calls == []
    if isinstance(proceed, ScreenProceed):
        # Caller retains authorization; the helper only recommends.
        pass
    else:
        expensive_call()
    assert calls == []


def test_results_are_distinct_frozen_and_not_noul_decision():
    proceed = screen_noul(1_000_000, threshold=1_000_000)
    skip = screen_noul(0, threshold=1)
    fallback = screen_noul(None, threshold=0)
    assert type(proceed) is ScreenProceed
    assert type(skip) is ScreenSkip
    assert type(fallback) is ScreenFallback
    assert proceed != skip != fallback
    assert not isinstance(proceed, (NoulDecision, ScreenSkip, ScreenFallback))
    from dataclasses import FrozenInstanceError
    with pytest.raises(FrozenInstanceError):
        proceed.p_true = 0  # type: ignore[misc]
    with pytest.raises(FrozenInstanceError):
        skip.p_true = 1  # type: ignore[misc]


def test_only_proceed_is_truthy():
    """Naïve `if screen_noul(...)` must not treat skip/fallback as permission."""
    assert bool(screen_noul(800_000, threshold=800_000)) is True
    assert bool(screen_noul(799_999, threshold=800_000)) is False
    assert bool(screen_noul(None, threshold=0)) is False
    assert bool(screen_noul(True, threshold=0)) is False
    calls = []
    if screen_noul(None, threshold=0):
        calls.append('fallback proceeded')
    if screen_noul(0, threshold=1):
        calls.append('skip proceeded')
    if screen_noul(1, threshold=1):
        calls.append('proceed')
    assert calls == ['proceed']

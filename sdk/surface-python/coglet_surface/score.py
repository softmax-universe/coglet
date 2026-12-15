"""Optional, pure local ordered Score helpers; not a wire protocol or guest SDK.

Import this module directly::

    from coglet_surface.score import ScoreAnswer, ScoreResult, ScoreScale

It is not re-exported from ``coglet_surface``. Callers supply recorded answers
(or an Exception for a failed backend call). Nothing here calls a backend,
executes a level, or grants authority. Host conventions live in
``crates/coglet-llm/src/decide.rs``; this module ports those rules, not code.
"""
from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass

from .decision import Escalation, EscalationReason, probability_millionths

_SCALE = 1_000_000


def _utf8_label(label: object) -> bool:
    """Nonempty exact Unicode scalar string of at most 1024 UTF-8 bytes."""
    if type(label) is not str or not label:
        return False
    try:
        return len(label.encode('utf-8')) <= 1024
    except UnicodeEncodeError:
        return False


@dataclass(frozen=True)
class ScoreAnswer:
    """Local input record; score is a zero-based ordinal, not a probability.

    Routing validates all fields, including full scale-label distribution.
    Confidence is backend-reported, not a measured calibration guarantee, and
    need not equal the selected level's probability.
    """
    score: int
    probabilities: dict[str, int]
    confidence: int


@dataclass(frozen=True)
class ScoreResult:
    """Ordinal and exact offered label after validation and confidence routing.

    Not permission/approval to perform effects. A fallback never silently
    chooses the first (zero) level.
    """
    ordinal: int
    label: str
    confidence: int


@dataclass(frozen=True, slots=True, init=False)
class ScoreScale:
    """Snapshot 2..255 ordered labels whose meaning the caller has defined.

    Label rules match the host Score question: unique nonempty Unicode scalar
    strings, <=1024 UTF-8 bytes, exact (no normalization or sorting). Ordinals
    are zero-based. This is configuration, not a grant or provider call.
    """

    _levels: tuple[str, ...]

    def __init__(self, levels: Sequence[str]) -> None:
        if type(levels) not in (list, tuple) or not 2 <= len(levels) <= 255:
            raise ValueError('score scale requires 2..255 levels')
        snapshot: list[str] = []
        seen: set[str] = set()
        for label in levels:
            if not _utf8_label(label) or label in seen:
                raise ValueError(
                    'score scale requires distinct nonempty Unicode scalar labels of at most 1024 UTF-8 bytes',
                )
            seen.add(label)
            snapshot.append(label)
        object.__setattr__(self, '_levels', tuple(snapshot))

    @property
    def levels(self) -> tuple[str, ...]:
        return self._levels

    def select(self, answer: object, *, threshold: int) -> ScoreResult | Escalation:
        """Validate a supplied answer and select, or return an explicit refusal.

        Invalid configuration raises ValueError; malformed answers refuse. Pass
        an Exception instance for backend failure; it is not raised or inspected.
        The recorded ordinal is used as-is: no argmax over the distribution.
        Equality with the threshold succeeds. No callbacks or retries run.
        """
        probability_millionths(threshold)
        if isinstance(answer, Exception):
            return Escalation(EscalationReason.BACKEND_ERROR)
        if type(answer) is not ScoreAnswer:
            return Escalation(EscalationReason.INVALID_ANSWER)
        try:
            if type(answer.score) is not int:
                raise ValueError('score must be a zero-based ordinal')
            if not 0 <= answer.score < len(self._levels):
                raise ValueError('score ordinal is outside the scale')
            confidence = probability_millionths(answer.confidence)
            if type(answer.probabilities) is not dict:
                raise ValueError('distribution must be a plain dict')
            distribution = answer.probabilities.copy()
            if (any(type(label) is not str for label in distribution)
                    or set(distribution) != set(self._levels)
                    or sum(probability_millionths(p) for p in distribution.values()) != _SCALE):
                raise ValueError('distribution must cover the scale and sum to 1000000')
        except (ValueError, TypeError):
            return Escalation(EscalationReason.INVALID_ANSWER)
        if confidence < threshold:
            return Escalation(EscalationReason.LOW_CONFIDENCE)
        ordinal = answer.score
        return ScoreResult(ordinal, self._levels[ordinal], confidence)

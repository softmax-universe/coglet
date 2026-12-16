"""Bounded, caller-owned composition of recorded atomic Noul probabilities.

This is not weighted_score's ordinal candidate ranking. No provider, callback,
I/O, effect, legality check or authority inference occurs here.
"""
from __future__ import annotations

from dataclasses import dataclass

from .decision import (
    Escalation, EscalationReason, NoulAnswer, NoulScore,
    _utf8_label, probability_millionths,
)

MAX_COMPONENTS = 255
MAX_WEIGHT = (1 << 63) - 1


def _sequence(value: object, count: int) -> bool:
    return type(value) in (list, tuple) and len(value) == count


@dataclass(frozen=True)
class CompositeScoreComponent:
    """Exact UTF-8 question ID, positive Int64 weight and confidence threshold.

    threshold is integer millionths of max(P(true), P(false)), not P(true).
    An explicit zero disables confidence screening; a 50/50 answer may then
    contribute to a score, but route_noul still refuses to classify that tie.
    """
    question_id: str
    weight: int
    threshold: int


@dataclass(frozen=True, slots=True, init=False)
class CompositeScore:
    """Snapshot 1..255 components with distinct IDs (1..1024 UTF-8 bytes).

    score accepts a plain list/tuple of (question_id, NoulAnswer) pairs, exactly
    once per component, or Exception instances for recorded backend failures.
    The probabilities are independent, NOT a distribution summing to one.

    Like surface Go/Swift composition, the result is
    floor(sum(weight * P(true)) / sum(weight)), rounded once after summation.
    Total weight and numerator must fit signed Int64. Python arbitrary-precision
    intermediates are checked, never wrapped, rescaled or converted to floats.
    Swift's full positive Int64 weight range is supported (Go's conservative
    per-weight ceiling is smaller); overflow refuses the entire score.

    Invalid configuration raises ValueError. Invalid evidence (including
    arithmetic overflow) takes precedence over backend failure, then low
    confidence, independent of answer order. No partial score is returned.
    Inputs are not mutated. Callers must not concurrently mutate their inputs.
    Unlike decision.composite_noul this operation floors rather than rounding
    to nearest, screens explicit component thresholds and checks Int64 bounds.
    Use route_noul(NoulAnswer(result.millionths), threshold=...) for a separate
    caller-owned truth decision; this score is neither confidence nor approval.
    """
    _components: tuple[CompositeScoreComponent, ...]
    _total_weight: int

    def __init__(self, components: object) -> None:
        if type(components) not in (list, tuple) or not 1 <= len(components) <= MAX_COMPONENTS:
            raise ValueError('requires 1..255 components')
        seen: set[str] = set()
        snapshot: list[CompositeScoreComponent] = []
        total = 0
        for component in components:
            if type(component) is not CompositeScoreComponent:
                raise ValueError('requires CompositeScoreComponent records')
            if not _utf8_label(component.question_id) or component.question_id in seen:
                raise ValueError('invalid or duplicate component ID')
            if type(component.weight) is not int or not 1 <= component.weight <= MAX_WEIGHT:
                raise ValueError('weight must be a positive Int64 integer')
            probability_millionths(component.threshold)
            total += component.weight
            if total > MAX_WEIGHT:
                raise ValueError('total weight exceeds Int64')
            seen.add(component.question_id)
            snapshot.append(component)
        object.__setattr__(self, '_components', tuple(snapshot))
        object.__setattr__(self, '_total_weight', total)

    @property
    def components(self) -> tuple[CompositeScoreComponent, ...]:
        return self._components

    def score(self, answers: object) -> NoulScore | Escalation:
        """Validate exact whole-batch coverage and every answer before output."""
        if isinstance(answers, Exception):
            return Escalation(EscalationReason.BACKEND_ERROR)
        invalid = Escalation(EscalationReason.INVALID_ANSWER)
        if not _sequence(answers, len(self._components)):
            return invalid
        weights = {c.question_id: c for c in self._components}
        recorded: dict[str, object] = {}
        for pair in answers:
            if not _sequence(pair, 2):
                return invalid
            name, answer = pair
            if not _utf8_label(name) or name not in weights or name in recorded:
                return invalid
            recorded[name] = answer
        numerator = 0
        failed = low = False
        for name, answer in recorded.items():
            if isinstance(answer, Exception):
                failed = True
                continue
            if type(answer) is not NoulAnswer:
                return invalid
            try:
                probability = probability_millionths(answer.noul)
            except ValueError:
                return invalid
            component = weights[name]
            low |= max(probability, 1_000_000 - probability) < component.threshold
            numerator += component.weight * probability
            if numerator > MAX_WEIGHT:
                return invalid
        if failed:
            return Escalation(EscalationReason.BACKEND_ERROR)
        if low:
            return Escalation(EscalationReason.LOW_CONFIDENCE)
        return NoulScore(numerator // self._total_weight)

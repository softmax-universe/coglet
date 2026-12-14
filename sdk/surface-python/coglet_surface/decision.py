"""Optional, pure local decision helpers; not a wire protocol or guest SDK.

Callers supply recorded answers (or an Exception for a failed backend call).
Nothing here calls a backend, executes a candidate, or grants authority.
"""
from __future__ import annotations

from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from enum import Enum
from typing import Generic, TypeVar

T = TypeVar('T')
_SCALE = 1_000_000


def probability_millionths(value: int) -> int:
    """Validate an exact integer probability in 0..1_000_000 (bool is not int)."""
    if type(value) is not int or not 0 <= value <= _SCALE:
        raise ValueError('probability must be integer millionths in 0..1000000')
    return value


class EscalationReason(Enum):
    LOW_CONFIDENCE = 'low_confidence'
    INVALID_ANSWER = 'invalid_answer'
    UNOFFERED_CHOICE = 'unoffered_choice'
    BACKEND_ERROR = 'backend_error'


@dataclass(frozen=True)
class Escalation:
    """Explicit refusal to select; the caller owns fallback/escalation policy."""
    reason: EscalationReason


@dataclass(frozen=True)
class Selected(Generic[T]):
    """The exact caller-owned object, not a copy or an executed action."""
    label: str
    candidate: T
    confidence: int


@dataclass(frozen=True)
class ChoiceAnswer:
    """Local input record, mirroring host Choice conventions; no codec/transport.

    Routing validates all fields, including the full offered-label distribution.
    Confidence is backend-reported, not a measured calibration guarantee.
    """
    choice: str
    probabilities: Mapping[str, int]
    confidence: int


@dataclass(frozen=True)
class NoulAnswer:
    """Local probability that the statement is true, in integer millionths."""
    noul: int


@dataclass(frozen=True)
class NoulDecision:
    """Confident truth classification, NOT permission/approval to perform effects.

    A confident false answer retains value=False. At an exact 50/50 tie the
    classifier escalates even if the caller configured a threshold <= 500000.
    """
    value: bool
    confidence: int


class LegalMenu(Generic[T]):
    """Snapshot 2..255 labelled references whose legality the caller has checked.

    Label rules match the host: unique nonempty strings, <=1024 UTF-8 bytes.
    Candidate objects remain caller-owned and may be mutable; recheck legality
    and grants immediately before any eventual effect.
    """
    def __init__(self, entries: Sequence[tuple[str, T]]) -> None:
        if not isinstance(entries, (list, tuple)) or not 2 <= len(entries) <= 255:
            raise ValueError('menu requires 2..255 labelled candidates')
        candidates: dict[str, T] = {}
        for entry in entries:
            if not isinstance(entry, (list, tuple)) or len(entry) != 2:
                raise ValueError('menu entries must be (label, candidate) pairs')
            label, candidate = entry
            if type(label) is not str or not label or label in candidates:
                raise ValueError('menu labels must be unique nonempty strings')
            try:
                valid = len(label.encode('utf-8')) <= 1024
            except UnicodeEncodeError:
                valid = False
            if not valid:
                raise ValueError('menu labels must be <=1024 UTF-8 bytes')
            candidates[label] = candidate
        self._candidates = candidates

    @property
    def labels(self) -> tuple[str, ...]:
        return tuple(self._candidates)

    def select(self, answer: object, *, threshold: int) -> Selected[T] | Escalation:
        """Validate a supplied answer and select, or return an explicit refusal.

        Invalid configuration raises ValueError; malformed answers refuse. Pass
        an Exception instance for backend failure; it is not raised or inspected.
        No callbacks (including callable candidates) are invoked or retried.
        """
        probability_millionths(threshold)
        if isinstance(answer, Exception):
            return Escalation(EscalationReason.BACKEND_ERROR)
        if type(answer) is not ChoiceAnswer:
            return Escalation(EscalationReason.INVALID_ANSWER)
        try:
            confidence = probability_millionths(answer.confidence)
            if type(answer.choice) is not str:
                raise ValueError('choice must be a label')
            if answer.choice not in self._candidates:
                return Escalation(EscalationReason.UNOFFERED_CHOICE)
            if not isinstance(answer.probabilities, Mapping):
                raise ValueError('distribution must be a mapping')
            distribution = dict(answer.probabilities)
            if (any(type(label) is not str for label in distribution)
                    or distribution.keys() != self._candidates.keys()
                    or sum(probability_millionths(p) for p in distribution.values()) != _SCALE):
                raise ValueError('distribution must cover the menu and sum to 1000000')
        except (ValueError, TypeError):
            return Escalation(EscalationReason.INVALID_ANSWER)
        if confidence < threshold:
            return Escalation(EscalationReason.LOW_CONFIDENCE)
        return Selected(answer.choice, self._candidates[answer.choice], confidence)


def route_noul(answer: object, *, threshold: int) -> NoulDecision | Escalation:
    """Route by max(P(true), P(false)), retaining truth separately from certainty."""
    probability_millionths(threshold)
    if isinstance(answer, Exception):
        return Escalation(EscalationReason.BACKEND_ERROR)
    if type(answer) is not NoulAnswer:
        return Escalation(EscalationReason.INVALID_ANSWER)
    try:
        p_true = probability_millionths(answer.noul)
    except ValueError:
        return Escalation(EscalationReason.INVALID_ANSWER)
    confidence = max(p_true, _SCALE - p_true)
    if confidence < threshold or p_true == _SCALE // 2:
        return Escalation(EscalationReason.LOW_CONFIDENCE)
    return NoulDecision(p_true > _SCALE // 2, confidence)

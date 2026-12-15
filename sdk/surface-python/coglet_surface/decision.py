"""Optional, pure local decision helpers; not a wire protocol or guest SDK.

Callers supply recorded answers (or an Exception for a failed backend call).
Nothing here calls a backend, executes a candidate, or grants authority.
"""
from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
from enum import Enum
from typing import Generic, TypeVar

T = TypeVar('T')
_SCALE = 1_000_000
MAX_COMPOSITE_COMPONENTS = 255
MAX_COMPOSITE_WEIGHT = 1_000_000_000_000


def _component_name(name: object) -> bool:
    if type(name) is not str or not name:
        return False
    try:
        return len(name) <= 1024 and len(name.encode('utf-8')) <= 1024
    except UnicodeEncodeError:
        return False


@dataclass(frozen=True)
class NoulScore:
    """Weighted mean of P(true) in millionths, NOT confidence or authorization.

    A high mean does not imply that every component is true. In particular this
    value must never replace an independent required approval or safety gate.
    """
    millionths: int


def composite_noul(weights: dict[str, int], answers: object) -> NoulScore | Escalation:
    """Combine named caller-supplied NoulAnswer records, without I/O or effects.

    Configuration is a plain dict of 1..255 nonempty case-sensitive names (each
    <=1024 UTF-8 bytes, no normalization) to positive integer weights <=10^12.
    Weight units are arbitrary; only ratios matter. Invalid configuration raises
    ValueError, including empty/zero-total weights. Bools/subclasses are refused.

    Answers must be a plain dict with exactly those names and valid NoulAnswer
    values, or an Exception for failure (whole call or individual component).
    Malformed/failed answers return Escalation, never a partial/default score.
    Custom containers are refused without invoking their methods. This is input
    hygiene, not a sandbox or validation of recording provenance/calibration.

    Exact integer arithmetic rounds the final mean once to nearest millionth,
    with exact halves rounded up. Input order and ambient float/Decimal modes
    cannot affect a successful result. Nothing authenticates inputs or infers
    permission; callers retain freshness, legality, grants and effect checks.
    """
    if type(weights) is not dict or not 1 <= len(weights) <= MAX_COMPOSITE_COMPONENTS:
        raise ValueError('weights require 1..255 named components')
    configured = weights.copy()
    for name, weight in configured.items():
        if not _component_name(name):
            raise ValueError('component names must be nonempty and <=1024 UTF-8 bytes')
        if type(weight) is not int or not 1 <= weight <= MAX_COMPOSITE_WEIGHT:
            raise ValueError('weights must be positive integers <=1000000000000')
    if isinstance(answers, Exception):
        return Escalation(EscalationReason.BACKEND_ERROR)
    if type(answers) is not dict or len(answers) != len(configured):
        return Escalation(EscalationReason.INVALID_ANSWER)
    recorded = answers.copy()
    if (any(not _component_name(name) for name in recorded)
            or recorded.keys() != configured.keys()):
        return Escalation(EscalationReason.INVALID_ANSWER)
    # Validate the whole set first; malformed data takes precedence over backend
    # failures so even mixed invalid sets have an order-independent refusal.
    failed = False
    numerator = 0
    for name, answer in recorded.items():
        if isinstance(answer, Exception):
            failed = True
            continue
        if type(answer) is not NoulAnswer:
            return Escalation(EscalationReason.INVALID_ANSWER)
        try:
            probability = probability_millionths(answer.noul)
        except ValueError:
            return Escalation(EscalationReason.INVALID_ANSWER)
        numerator += configured[name] * probability
    if failed:
        return Escalation(EscalationReason.BACKEND_ERROR)
    total = sum(configured.values())
    return NoulScore((numerator + total // 2) // total)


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
    probabilities: dict[str, int]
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
        if type(entries) not in (list, tuple) or not 2 <= len(entries) <= 255:
            raise ValueError('menu requires 2..255 labelled candidates')
        candidates: dict[str, T] = {}
        for entry in entries:
            if type(entry) not in (list, tuple) or len(entry) != 2:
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
            if type(answer.probabilities) is not dict:
                raise ValueError('distribution must be a plain dict')
            distribution = answer.probabilities.copy()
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

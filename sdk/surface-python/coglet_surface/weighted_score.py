"""Bounded, pure local composition of recorded ordered Score answers.

Import directly from coglet_surface.weighted_score; no package-root exports,
wire types, providers, callbacks, credentials, recording or effects are added.
Requires coglet_surface.score. The caller owns question meanings, comparable
ordinal spacing, confidence policy, legality and any eventual action.

Each criterion contributes weight * ordinal/(level_count-1), reversed for
LOWER_IS_BETTER, then the sum is divided by total weight. This is an explicit
linear ordinal normalization, NOT an expected value of the distribution.
All arithmetic uses exact fractions; no float/Decimal context or rounding.
"""
from __future__ import annotations

from dataclasses import dataclass
from enum import Enum
from fractions import Fraction
from typing import Any, TypeGuard

from .decision import Escalation, EscalationReason, probability_millionths
from .score import ScoreAnswer, ScoreResult, ScoreScale

MAX_CRITERIA = 64
MAX_CANDIDATES = 255
MAX_CELLS = 4096
MAX_WEIGHT = 1_000_000


class Direction(Enum):
    HIGHER_IS_BETTER = 'higher_is_better'
    LOWER_IS_BETTER = 'lower_is_better'


class TiePolicy(Enum):
    ABSTAIN = 'abstain'
    FIRST_DECLARED = 'first_declared'


def _identifier(value: object) -> bool:
    if type(value) is not str or not value:
        return False
    try:
        return len(value.encode('utf-8')) <= 1024
    except UnicodeEncodeError:
        return False


def _sequence(value: object, minimum: int, maximum: int) -> TypeGuard[list[Any] | tuple[Any, ...]]:
    return isinstance(value, (list, tuple)) and type(value) in (list, tuple) and minimum <= len(value) <= maximum


@dataclass(frozen=True)
class ScoreCriterion:
    """Caller configuration; weight is a positive integer <= MAX_WEIGHT.

    Scale order is exact, direction and confidence threshold are required.
    IDs are distinct nonempty Unicode scalar strings <=1024 UTF-8 bytes.
    """
    question_id: str
    scale: ScoreScale
    weight: int
    direction: Direction
    threshold: int


@dataclass(frozen=True)
class RankedScore:
    candidate_id: str
    value: Fraction


@dataclass(frozen=True)
class WeightedScoreResult:
    """Descending normalized scores; ties retain declared candidate order.

    tied contains ALL top IDs. winner is None for an abstained top tie, otherwise
    the unique top ID or explicitly requested first-declared tied ID. This is
    a local recommendation, never execution authority or calibrated confidence.
    """
    ranking: tuple[RankedScore, ...]
    tied: tuple[str, ...]
    winner: str | None


@dataclass(frozen=True, slots=True, init=False)
class WeightedScore:
    """Snapshot 1..64 criteria and 2..255 candidate IDs (<=4096 cells).

    Configuration errors raise ValueError. aggregate takes a plain list/tuple
    of (candidate_id, answers) pairs; answers is a plain list/tuple of
    (question_id, ScoreAnswer) pairs, exactly once per configured question.
    Neither candidate nor question response order affects the result.
    Use Exception instances for recorded backend failures, not provider calls.

    Malformed, backend-failed or low-confidence evidence refuses the ENTIRE
    ranking, including evidence for candidates that would otherwise lose.
    Invalid evidence takes precedence over backend failure, then low confidence.
    An exact confidence threshold succeeds, as in ScoreScale.select.
    """
    _criteria: tuple[ScoreCriterion, ...]
    _candidate_ids: tuple[str, ...]
    _tie_policy: TiePolicy

    def __init__(self, criteria: object, candidate_ids: object, *, tie_policy: TiePolicy) -> None:
        if not _sequence(criteria, 1, MAX_CRITERIA):
            raise ValueError('requires 1..64 criteria')
        if not _sequence(candidate_ids, 2, MAX_CANDIDATES):
            raise ValueError('requires 2..255 candidate IDs')
        if len(criteria) * len(candidate_ids) > MAX_CELLS:
            raise ValueError('too many candidate/question cells')
        if type(tie_policy) is not TiePolicy:
            raise ValueError('explicit TiePolicy required')
        ids: set[str] = set()
        for candidate_id in candidate_ids:
            if not _identifier(candidate_id) or candidate_id in ids:
                raise ValueError('invalid or duplicate candidate ID')
            ids.add(candidate_id)
        questions: set[str] = set()
        snapshot: list[ScoreCriterion] = []
        for criterion in criteria:
            if type(criterion) is not ScoreCriterion:
                raise ValueError('requires ScoreCriterion records')
            if not _identifier(criterion.question_id) or criterion.question_id in questions:
                raise ValueError('invalid or duplicate question ID')
            if type(criterion.scale) is not ScoreScale:
                raise ValueError('requires ScoreScale')
            if type(criterion.weight) is not int or not 1 <= criterion.weight <= MAX_WEIGHT:
                raise ValueError('weight must be integer in 1..1000000')
            if type(criterion.direction) is not Direction:
                raise ValueError('explicit Direction required')
            probability_millionths(criterion.threshold)
            questions.add(criterion.question_id)
            snapshot.append(ScoreCriterion(
                criterion.question_id, ScoreScale(criterion.scale.levels),
                criterion.weight, criterion.direction, criterion.threshold,
            ))
        object.__setattr__(self, '_criteria', tuple(snapshot))
        object.__setattr__(self, '_candidate_ids', tuple(candidate_ids))
        object.__setattr__(self, '_tie_policy', tie_policy)

    def aggregate(self, answers: object) -> WeightedScoreResult | Escalation:
        """Validate every bounded input before publishing any ranking/winner."""
        if isinstance(answers, Exception):
            return Escalation(EscalationReason.BACKEND_ERROR)
        invalid = Escalation(EscalationReason.INVALID_ANSWER)
        if not _sequence(answers, len(self._candidate_ids), len(self._candidate_ids)):
            return invalid
        by_candidate: dict[str, dict[str, object]] = {}
        questions = {c.question_id for c in self._criteria}
        for entry in answers:
            if not _sequence(entry, 2, 2):
                return invalid
            candidate_id, values = entry
            if (not _identifier(candidate_id) or candidate_id not in self._candidate_ids
                    or candidate_id in by_candidate
                    or not _sequence(values, len(questions), len(questions))):
                return invalid
            by_question: dict[str, object] = {}
            for pair in values:
                if not _sequence(pair, 2, 2):
                    return invalid
                question_id, answer = pair
                if (not _identifier(question_id) or question_id not in questions
                        or question_id in by_question):
                    return invalid
                by_question[question_id] = answer
            by_candidate[candidate_id] = by_question
        rows: list[RankedScore] = []
        refusals: set[EscalationReason] = set()
        total_weight = sum(c.weight for c in self._criteria)
        for candidate_id in self._candidate_ids:
            total = Fraction(0)
            for criterion in self._criteria:
                answer = by_candidate[candidate_id][criterion.question_id]
                # Bound distribution copying in the existing Score validator.
                if (type(answer) is ScoreAnswer and type(answer.probabilities) is dict
                        and len(answer.probabilities) != len(criterion.scale.levels)):
                    return invalid
                selected = criterion.scale.select(answer, threshold=criterion.threshold)
                if isinstance(selected, Escalation):
                    refusals.add(selected.reason)
                    continue
                assert type(selected) is ScoreResult
                denominator = len(criterion.scale.levels) - 1
                ordinal = selected.ordinal
                if criterion.direction is Direction.LOWER_IS_BETTER:
                    ordinal = denominator - ordinal
                total += criterion.weight * Fraction(ordinal, denominator)
            rows.append(RankedScore(candidate_id, total / total_weight))
        for reason in (EscalationReason.INVALID_ANSWER, EscalationReason.BACKEND_ERROR,
                       EscalationReason.LOW_CONFIDENCE):
            if reason in refusals:
                return Escalation(reason)
        rows.sort(key=lambda row: row.value, reverse=True)
        tied = tuple(row.candidate_id for row in rows if row.value == rows[0].value)
        winner = tied[0] if len(tied) == 1 or self._tie_policy is TiePolicy.FIRST_DECLARED else None
        return WeightedScoreResult(tuple(rows), tied, winner)

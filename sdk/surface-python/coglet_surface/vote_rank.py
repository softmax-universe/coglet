"""Opt-in, bounded asynchronous Vote/Rank orchestration; no provider or effects.

Import from this module. Callbacks own authorized gateway requests, budgets,
recording and cancellation. Results recommend candidate IDs, never actions.
"""
from __future__ import annotations

import asyncio
import math
from collections.abc import Awaitable, Callable
from dataclasses import dataclass
from enum import Enum

from .decision import probability_millionths


class Outcome(Enum):
    SELECTED = 'selected'
    AMBIGUOUS = 'ambiguous'
    ABSTAINED = 'abstained'
    INVALID_ANSWER = 'invalid_answer'
    BACKEND_ERROR = 'backend_error'
    TIMEOUT = 'timeout'
    LOW_CONFIDENCE = 'low_confidence'


@dataclass(frozen=True)
class Ballot:
    """A choice of offered ID, or explicit abstention; confidence in millionths."""
    choice: str | None
    confidence: int


@dataclass(frozen=True)
class PeerRanking:
    """Complete best-first permutation of offered IDs, not free-form prose."""
    order: tuple[str, ...]
    confidence: int


@dataclass(frozen=True)
class VoteRequest:
    question: str
    candidate_ids: tuple[str, ...]


@dataclass(frozen=True)
class RankRequest:
    question: str
    candidate_ids: tuple[str, ...]
    # Model identities are withheld; this is not a guarantee of blind judging.
    peer_choices: tuple[str | None, ...]


@dataclass(frozen=True)
class Voter:
    model_id: str
    vote: Callable[[VoteRequest], Awaitable[Ballot]]
    rank: Callable[[RankRequest], Awaitable[PeerRanking]] | None = None


@dataclass(frozen=True)
class EnsembleResult:
    outcome: Outcome
    winner: str | None
    round: int
    # Configured model order, irrespective of completion order. Failed cells
    # contain an Outcome, never exception text or partially parsed payloads.
    ballots: tuple[Ballot | Outcome, ...]
    rankings: tuple[PeerRanking | Outcome, ...] = ()


def _text(value: object, limit: int) -> bool:
    if type(value) is not str or not value or len(value) > limit:
        return False
    try:
        return len(value.encode('utf-8')) <= limit
    except UnicodeEncodeError:
        return False


def _confidence(value: object) -> bool:
    return type(value) is int and 0 <= value <= 1_000_000


async def _call(callback, request, timeout):
    try:
        return await asyncio.wait_for(callback(request), timeout)
    except TimeoutError:
        return Outcome.TIMEOUT
    except Exception:  # noqa: BLE001 -- isolate caller backends, never expose their payloads
        return Outcome.BACKEND_ERROR


def _failure(cells, threshold):
    # Whole-round validation precedes failure, timeout, then confidence checks.
    for reason in (Outcome.INVALID_ANSWER, Outcome.BACKEND_ERROR, Outcome.TIMEOUT):
        if any(cell is reason for cell in cells):
            return reason
    if any(cell.confidence < threshold for cell in cells):
        return Outcome.LOW_CONFIDENCE
    return None


@dataclass(frozen=True, init=False)
class VoteRank:
    """Two or three explicit models; strict majority, optionally peer ranking.

    Configuration errors raise ValueError before callbacks run. Every cell must
    validate and meet threshold; a failed minority cannot silently disappear.
    No retry, automatic model selection, provider configuration or execution.
    """
    voters: tuple[Voter, ...]
    candidate_ids: tuple[str, ...]
    threshold: int
    timeout: float
    cross_rank: bool

    def __init__(self, voters: object, candidate_ids: object, *, threshold: int,
                 timeout: float = 10.0, cross_rank: bool = False):
        if type(voters) not in (tuple, list) or not 2 <= len(voters) <= 3:
            raise ValueError('requires two or three models')
        if type(candidate_ids) not in (tuple, list) or not 2 <= len(candidate_ids) <= 16:
            raise ValueError('requires 2..16 candidate IDs')
        if any(not _text(c, 1024) for c in candidate_ids):
            raise ValueError('invalid candidate ID')
        if len(set(candidate_ids)) != len(candidate_ids):
            raise ValueError('duplicate candidate ID')
        probability_millionths(threshold)
        if (type(timeout) not in (int, float) or not math.isfinite(timeout)
                or not 0 < timeout <= 30):
            raise ValueError('timeout must be finite and in (0, 30] seconds')
        if type(cross_rank) is not bool:
            raise ValueError('cross_rank must be bool')
        ids = set()
        for voter in voters:
            if (type(voter) is not Voter or not _text(voter.model_id, 1024)
                    or voter.model_id in ids or not callable(voter.vote)
                    or (cross_rank and not callable(voter.rank))):
                raise ValueError('invalid, duplicate or incomplete model')
            ids.add(voter.model_id)
        object.__setattr__(self, 'voters', tuple(voters))
        object.__setattr__(self, 'candidate_ids', tuple(candidate_ids))
        object.__setattr__(self, 'threshold', threshold)
        object.__setattr__(self, 'timeout', timeout)
        object.__setattr__(self, 'cross_rank', cross_rank)

    async def decide(self, question: str) -> EnsembleResult:
        """Fan out once; rank only a valid, confident but ambiguous vote.

        Callbacks must be cancellation-cooperative async functions. Cancellation
        by the caller propagates. A timeout is not proof of no provider spend.
        """
        if not _text(question, 16_384):
            raise ValueError('question must be nonempty and <=16384 UTF-8 bytes')
        request = VoteRequest(question, self.candidate_ids)
        raw = await asyncio.gather(*(
            _call(v.vote, request, self.timeout) for v in self.voters))
        ballots = tuple(self._ballot(cell) for cell in raw)
        failure = _failure(ballots, self.threshold)
        if failure:
            return EnsembleResult(failure, None, 1, ballots)
        for candidate in self.candidate_ids:
            if sum(b.choice == candidate for b in ballots) > len(self.voters) // 2:
                return EnsembleResult(Outcome.SELECTED, candidate, 1, ballots)
        if all(b.choice is None for b in ballots):
            return EnsembleResult(Outcome.ABSTAINED, None, 1, ballots)
        if not self.cross_rank:
            return EnsembleResult(Outcome.AMBIGUOUS, None, 1, ballots)
        raw = await asyncio.gather(*(
            _call(v.rank, RankRequest(question, self.candidate_ids,
                                     tuple(b.choice for j, b in enumerate(ballots) if j != i)),
                  self.timeout) for i, v in enumerate(self.voters)))
        rankings = tuple(self._ranking(cell) for cell in raw)
        failure = _failure(rankings, self.threshold)
        if failure:
            return EnsembleResult(failure, None, 2, ballots, rankings)
        # Borda ordering alone cannot manufacture consensus. Require BOTH a
        # unique highest Borda score and a strict majority of first places.
        scores = {c: sum(len(self.candidate_ids) - 1 - r.order.index(c)
                         for r in rankings) for c in self.candidate_ids}
        top = [c for c, score in scores.items() if score == max(scores.values())]
        winner = None
        if len(top) == 1 and sum(r.order[0] == top[0] for r in rankings) > len(self.voters) // 2:
            winner = top[0]
        return EnsembleResult(Outcome.SELECTED if winner else Outcome.AMBIGUOUS,
                              winner, 2, ballots, rankings)

    def _ballot(self, cell):
        if cell is Outcome.TIMEOUT or cell is Outcome.BACKEND_ERROR:
            return cell
        if (type(cell) is not Ballot or not _confidence(cell.confidence)
                or (cell.choice is not None
                    and (not _text(cell.choice, 1024) or cell.choice not in self.candidate_ids))):
            return Outcome.INVALID_ANSWER
        return cell

    def _ranking(self, cell):
        if cell is Outcome.TIMEOUT or cell is Outcome.BACKEND_ERROR:
            return cell
        if (type(cell) is not PeerRanking or not _confidence(cell.confidence)
                or type(cell.order) is not tuple or len(cell.order) != len(self.candidate_ids)
                or any(not _text(c, 1024) for c in cell.order)
                or set(cell.order) != set(self.candidate_ids)):
            return Outcome.INVALID_ANSWER
        return cell

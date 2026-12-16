"""Caller-owned power-law forgetting; no clock, persistence, or deletion.

Times are finite nonnegative logical memory-days supplied by the caller (for
example event time multiplied by forgetfulness), never wall time. This is only
the decay/use portion of idea #382, not recall ranking, sharing, or deduplication.
Import directly from ``coglet_surface.retention_decay``.

Runnable example (also checked by the tests)::

    >>> table = RetentionTable(capacity=2)
    >>> table.add(RetentionRecord.create('episode', 'Keep this text.', 'episode'))
    >>> table.add(RetentionRecord.create('promise', 'Do not forget.', 'fact', pinned=True))
    >>> before = table.get('episode').retention(10)
    >>> round(before, 3)
    0.547
    >>> used = table.use('episode', 10)
    >>> used.retention(20) > before
    True
    >>> table.sweep(10000, limit=2).ids
    ('episode',)
    >>> len(table.snapshot())  # Sweep reports candidates; it never deletes.
    2
    >>> table.get('episode').text
    'Keep this text.'
"""
from __future__ import annotations

from dataclasses import dataclass, replace
from typing import cast
import math

MAX_RETENTION_RECORDS = 4096


def _number(value: object, name: str, *, positive: bool = False) -> float:
    if type(value) not in (int, float):
        raise ValueError(f'{name} must be a finite number')
    try:
        result = float(cast(int | float, value))
    except (OverflowError, ValueError):
        raise ValueError(f'{name} is out of range') from None
    if not math.isfinite(result) or (result <= 0 if positive else result < 0):
        raise ValueError(f'invalid {name}')
    return result


def _bound(value: object, name: str, low: int, high: int) -> int:
    if type(value) is not int or not low <= value <= high:
        raise ValueError(f'{name} must be an integer in {low}..{high}')
    return value


@dataclass(frozen=True, slots=True)
class RetentionRecord:
    """Immutable record; text and IDs are preserved without normalization.

    ``create`` computes initial stability (episode=weight, fact=4*weight).
    The constructor also accepts explicit stability/last_used for caller-owned
    snapshots. Numbers are finite Python ints/floats normalized to binary64;
    booleans are not numbers. IDs are nonempty strings; text may be empty.
    All refusals raise ValueError. No reading operation counts as explicit use.
    """

    id: str
    text: str
    kind: str
    weight: float
    stability: float
    last_used: float
    pinned: bool = False

    def __post_init__(self) -> None:
        if type(self.id) is not str or not self.id:
            raise ValueError('id must be a nonempty string')
        if type(self.text) is not str:
            raise ValueError('text must be a string')
        if type(self.kind) is not str or self.kind not in ('episode', 'fact'):
            raise ValueError('kind must be episode or fact')
        if type(self.pinned) is not bool:
            raise ValueError('pinned must be a bool')
        for name in ('weight', 'stability', 'last_used'):
            object.__setattr__(self, name, _number(
                getattr(self, name), name, positive=name != 'last_used',
            ))

    @classmethod
    def create(cls, id: str, text: str, kind: str, *, weight: float = 1,
               now: float = 0, pinned: bool = False) -> RetentionRecord:
        """Create a record at the caller's logical time; reject overflow."""
        weight = _number(weight, 'weight', positive=True)
        stability = weight * (4 if kind == 'fact' else 1)
        return cls(id, text, kind, weight, stability, now, pinned)

    def retention(self, now: float) -> float:
        """Return (1 + 19/81 * elapsed/stability)**-0.5, or 1 if pinned.

        Time must not precede this record's last explicit use. Reads do not
        advance time. Nonfinite intermediate arithmetic is refused, including
        for a pinned record's invalid time; no underflow-based forgetting.
        """
        now = _number(now, 'now')
        if now < self.last_used:
            raise ValueError('logical time regressed')
        if self.pinned:
            return 1.0
        factor = 1 + ((19 / 81) * (now - self.last_used)) / self.stability
        if not math.isfinite(factor):
            raise ValueError('retention arithmetic overflow')
        return 1 / math.sqrt(factor)

    def use(self, now: float) -> RetentionRecord:
        """Return a new record with strengthened stability and last_used=now.

        Stability multiplies by 1+15*(1-retention). Pinned use advances time
        without changing stability. Weight, kind, ID and text never change.
        """
        retention = self.retention(now)
        stability = self.stability * (1 + 15 * (1 - retention))
        return replace(self, stability=stability, last_used=now)


@dataclass(frozen=True, slots=True)
class RetentionSweep:
    """Candidates in insertion order, plus the next offset (None at the end)."""

    ids: tuple[str, ...]
    next_offset: int | None


class RetentionTable:
    """Bounded, caller-owned records, serialized by the caller.

    ``add`` refuses duplicate IDs even when the record is identical. Capacity
    is 1..4096. Snapshots and sweep pages follow insertion order, never set/hash
    order. ``use`` replaces a record in place without moving it. Invalid calls
    change nothing. Times are monotonic per record, not table-wide: independent
    records may have independent histories. No internal clock is maintained.
    """

    def __init__(self, capacity: int = MAX_RETENTION_RECORDS) -> None:
        self._capacity = _bound(capacity, 'capacity', 1, MAX_RETENTION_RECORDS)
        self._records: dict[str, RetentionRecord] = {}
        self._order: list[str] = []

    @property
    def capacity(self) -> int:
        return self._capacity

    def snapshot(self) -> tuple[RetentionRecord, ...]:
        """Return immutable records in insertion order for caller inspection."""
        return tuple(self._records.values())

    def add(self, record: RetentionRecord) -> None:
        """Admit a validated record without changing its text or metadata."""
        if type(record) is not RetentionRecord:
            raise ValueError('record must be a RetentionRecord')
        if record.id in self._records:
            raise ValueError('duplicate record id')
        if len(self._records) >= self.capacity:
            raise ValueError('retention capacity exceeded')
        self._records[record.id] = record
        self._order.append(record.id)

    def get(self, id: str) -> RetentionRecord:
        """Inspect a record; unknown IDs raise ValueError, not implicit insert."""
        if type(id) is not str or id not in self._records:
            raise ValueError('unknown record id')
        return self._records[id]

    def use(self, id: str, now: float) -> RetentionRecord:
        """Validate the entire use before replacing the stored record."""
        updated = self.get(id).use(now)
        self._records[id] = updated
        return updated

    def sweep(self, now: float, *, start: int = 0, limit: int = 128) -> RetentionSweep:
        """Inspect at most limit records; return IDs strictly below 0.25.

        start is an insertion offset in 0..len(snapshot). limit is 1..4096,
        bounding *records examined*, not just results. Continue at next_offset
        using the same now and unchanged table for a consistent full sweep.
        Only visited records' times/arithmetic are validated; an invalid page
        raises ValueError without publishing partial results or changing state.
        Pinned records are never candidates. No deletion or repeat folding.
        """
        now = _number(now, 'now')
        start = _bound(start, 'start', 0, len(self._records))
        limit = _bound(limit, 'limit', 1, MAX_RETENTION_RECORDS)
        end = min(start + limit, len(self._records))
        # Index the page directly: work and temporary storage are O(limit).
        ids = tuple(id for id in self._order[start:end]
                    if self._records[id].retention(now) < 0.25)
        return RetentionSweep(ids, end if end < len(self._records) else None)

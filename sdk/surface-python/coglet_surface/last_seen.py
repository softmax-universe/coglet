"""Caller-owned last-seen observations, not authority or a memory ranking store.

Pure local bookkeeping: no clock reads, persistence, transport, or permissions.
Import from ``coglet_surface.last_seen``; see the package README for usage.
"""
from __future__ import annotations

from dataclasses import dataclass

MAX_ID_BYTES = 128
MAX_STATE_BYTES = 2048
MAX_LAST_SEEN = 4096
_MAX_TIME = (1 << 64) - 1


def _text(value: object, limit: int, name: str, *, identifier: bool = False) -> None:
    if type(value) is not str:
        raise ValueError(f'{name} must be a UTF-8 string')
    try:
        size = len(value.encode('utf-8'))
    except UnicodeEncodeError:
        raise ValueError(f'{name} must be a UTF-8 string') from None
    if size > limit or (identifier and (
        not value or any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in value)
    )):
        raise ValueError(f'invalid {name}')


@dataclass(frozen=True, slots=True)
class Diff:
    """A change not yet told to this reader; ``now=None`` means gone."""

    thing: str
    was: str
    now: str | None

    def render(self) -> str:
        now = 'gone' if self.now is None else self.now
        return f'{self.thing} was {self.was} when you last saw it. Now it is {now}.'


@dataclass(frozen=True, slots=True)
class LastSeenRow:
    """Immutable inspection record, containing only caller-supplied data."""

    reader: str
    thing: str
    state: str
    seen_ms: int


class LastSeenTable:
    """At most 4096 (reader, thing) rows, with one table-wide logical clock.

    IDs are nonempty, control-free Unicode strings of at most 128 UTF-8 bytes;
    state is at most 2048 UTF-8 bytes (empty is valid). No normalization occurs.
    Times must be exact Python ints in 0..2**64-1, nondecreasing across *all*
    readers. Equal times are valid. Every successful look advances the clock,
    including an absent thing that was never observed. Any refusal raises
    ValueError without changing rows or time. Removal frees capacity.

    The caller owns this mutable table and serializes access. Reader IDs are
    labels, not identities or grants; this table does not enforce visibility.
    """

    def __init__(self) -> None:
        self._rows: dict[tuple[str, str], LastSeenRow] = {}
        self._now_ms = 0

    @property
    def now_ms(self) -> int:
        """Last accepted logical time (initially zero)."""
        return self._now_ms

    def __len__(self) -> int:
        return len(self._rows)

    def snapshot(self) -> tuple[LastSeenRow, ...]:
        """Return detached immutable rows sorted by (reader, thing), for replay."""
        return tuple(self._rows[key] for key in sorted(self._rows))

    def look(self, reader: str, thing: str, now: str | None, now_ms: int) -> Diff | None:
        """Observe a state or explicit disappearance; return each change once.

        Initial and unchanged states return None. Disappearance returns a Diff
        only for an existing row, then removes it. Reappearance starts a fresh
        baseline. A missing input for one thing never removes any other row.
        """
        _text(reader, MAX_ID_BYTES, 'reader', identifier=True)
        _text(thing, MAX_ID_BYTES, 'thing', identifier=True)
        if now is not None:
            _text(now, MAX_STATE_BYTES, 'state')
        if type(now_ms) is not int or not 0 <= now_ms <= _MAX_TIME:
            raise ValueError('now_ms must be an integer in 0..2**64-1')
        if now_ms < self._now_ms:
            raise ValueError('logical time regressed')
        key = (reader, thing)
        prior = self._rows.get(key)
        if prior is None and now is not None and len(self._rows) >= MAX_LAST_SEEN:
            raise ValueError('last-seen capacity exceeded')

        # Validate the entire operation before committing rows or the clock.
        diff = None
        if prior is not None and prior.state != now:
            diff = Diff(thing, prior.state, now)
        if now is None:
            self._rows.pop(key, None)
        else:
            self._rows[key] = LastSeenRow(reader, thing, now, now_ms)
        self._now_ms = now_ms
        return diff

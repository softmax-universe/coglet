"""Caller-owned last-seen observations, not authority or a memory ranking store.

Pure local bookkeeping: no clock reads, persistence, transport, or permissions.
Import from ``coglet_surface.last_seen``; see the package README for usage.
"""
from __future__ import annotations

from dataclasses import dataclass

MAX_ID_BYTES = 128
MAX_STATE_BYTES = 2048
MAX_LAST_SEEN = 4096
MAX_BATCH = 256
MAX_OUTPUT_BYTES = MAX_BATCH * (2 * MAX_ID_BYTES + 2 * MAX_STATE_BYTES)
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


@dataclass(frozen=True, slots=True)
class Observation:
    """One explicit observation; omitted things are never inferred absent."""

    reader: str
    thing: str
    now: str | None
    now_ms: int


@dataclass(frozen=True, slots=True)
class ReaderDiff:
    """A detached change labelled with the reader who has now seen it."""

    reader: str
    diff: Diff


@dataclass(frozen=True, slots=True)
class OutputLimits:
    """Inclusive batch output bounds; zero allows only silent results.

    Text bytes count reader + thing + was + present now, not rendered prose.
    Bounds must be exact ints in 0..MAX_BATCH and 0..MAX_OUTPUT_BYTES.
    """

    diffs: int = MAX_BATCH
    text_bytes: int = MAX_OUTPUT_BYTES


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

    def observe_batch(
        self,
        observations: list[Observation] | tuple[Observation, ...],
        limits: OutputLimits = OutputLimits(),
    ) -> tuple[ReaderDiff, ...]:
        """Apply at most MAX_BATCH observations atomically in input order.

        Accept only a plain list/tuple of Observation records and OutputLimits;
        unknown containers/records are refused, never coerced or iterated.
        Duplicate (reader, thing) pairs refuse even if unchanged or absent.
        Each observation supplies its own nondecreasing exact-int u64 time,
        just as look does (equal times allowed). Empty input leaves time alone.
        Any ValueError, including an output budget refusal, preserves all rows
        and the clock. Output order follows input, excluding silent results.
        """
        if type(observations) not in (list, tuple):
            raise ValueError('observations must be a list or tuple')
        if len(observations) > MAX_BATCH:
            raise ValueError('batch limit exceeded')
        if type(limits) is not OutputLimits:
            raise ValueError('limits must be OutputLimits')
        for value, maximum in ((limits.diffs, MAX_BATCH),
                               (limits.text_bytes, MAX_OUTPUT_BYTES)):
            if type(value) is not int or not 0 <= value <= maximum:
                raise ValueError('invalid output limits')

        candidate = LastSeenTable()
        candidate._rows = self._rows.copy()  # immutable rows; bounded shallow copy
        candidate._now_ms = self._now_ms
        keys: set[tuple[str, str]] = set()
        output = []
        text_bytes = 0
        for observation in observations:
            if type(observation) is not Observation:
                raise ValueError('each observation must be an Observation')
            # look validates exact field types/UTF-8 before keys are hashed.
            diff = candidate.look(observation.reader, observation.thing,
                                  observation.now, observation.now_ms)
            key = (observation.reader, observation.thing)
            if key in keys:
                raise ValueError('duplicate reader/thing pair')
            keys.add(key)
            if diff is not None:
                text_bytes += sum(len(text.encode('utf-8')) for text in (
                    observation.reader, diff.thing, diff.was,
                    '' if diff.now is None else diff.now,
                ))
                if len(output) >= limits.diffs or text_bytes > limits.text_bytes:
                    raise ValueError('output limit exceeded')
                output.append(ReaderDiff(observation.reader, diff))

        result = tuple(output)
        self._rows = candidate._rows
        self._now_ms = candidate._now_ms
        return result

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

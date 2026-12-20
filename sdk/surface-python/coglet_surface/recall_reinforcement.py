"""Opt-in caller-owned initialization and transactional explicit recall use.

No I/O, provider, clock sampling, persistence, global state or prompt injection.
Import this submodule directly. All records must already be authorized by the
caller. Selection is separate and never counts as use. See RECALL_REINFORCEMENT.md.
"""
from dataclasses import dataclass, replace

from .recall_selection import (
    DAY_MS, PPM, MAX_RECORDS, MAX_ID_BYTES, RecallRecord, chance_ppm,
    select_recall, _integer, _sequence, _text,
)

MAX_STABILITY_MS = 3650 * DAY_MS
MAX_USES = (1 << 32) - 1
_U64 = (1 << 64) - 1


@dataclass(frozen=True, slots=True)
class RecallMemory:
    """Caller-owned use history plus the existing selection record.

    Construct with initialize_recall; decoded values are validated on every touch.
    record may contain mutable tags on input; outputs always detach them as tuples.
    """
    record: RecallRecord
    kind: str
    created_ms: int
    uses: int = 0


@dataclass(frozen=True, slots=True)
class RecallBatch:
    """Detached next records, in input order, and the next logical clock anchor."""
    records: tuple[RecallMemory, ...]
    clock_ms: int


def _kind(kind: str) -> None:
    if type(kind) is not str or kind not in ('episode', 'fact'):
        raise ValueError('kind must be episode or fact')


def initialize_recall(
    id: str, text: str, *, kind: str, now_ms: int, clock_ms: int = 0,
    tags: tuple[str, ...] | list[str] = (), weight_permille: int = 1000,
    pinned: bool = False,
) -> RecallMemory:
    """Initialize one episode (1 day) or fact (4 days), scaled by weight.

    now_ms and the caller's previous clock_ms are u64 event milliseconds.
    No insertion/ID uniqueness across calls is implied; touch validates the batch.
    """
    _kind(kind)
    _integer(now_ms, 'now_ms')
    _integer(clock_ms, 'clock_ms')
    if now_ms < clock_ms:
        raise ValueError('event time regressed')
    _integer(weight_permille, 'weight_permille', 1, 100_000)
    stability = (DAY_MS if kind == 'episode' else 4 * DAY_MS) * weight_permille // 1000
    record = RecallRecord(id, text, tags, weight_permille, now_ms,
                          max(1, min(MAX_STABILITY_MS, stability)), pinned)
    # Reuse the local selection contract, including exact types/UTF-8/tag bounds.
    select_recall([record], '', now_ms=now_ms, seed=0, limit=0)
    return RecallMemory(replace(record, tags=tuple(record.tags)), kind, now_ms)


def touch_recall(
    records: list[RecallMemory] | tuple[RecallMemory, ...],
    touch_ids: list[str] | tuple[str, ...], *, now_ms: int, clock_ms: int,
    forgetfulness_permille: int = 1000,
) -> RecallBatch:
    """Validate the entire batch, then reinforce exactly the explicitly used IDs.

    Retain returned clock_ms and pass it to the next call, including empty calls.
    Equal time is legal: each explicit call counts once, but no fade means no
    growth. Duplicate IDs within either input refuse rather than double-count.
    Unused records are validated and copied too. ValueError never changes inputs.
    Caller must serialize access to mutable input containers.
    """
    _sequence(records, MAX_RECORDS, 'records')
    _sequence(touch_ids, MAX_RECORDS, 'touch_ids')
    _integer(now_ms, 'now_ms')
    _integer(clock_ms, 'clock_ms')
    _integer(forgetfulness_permille, 'forgetfulness_permille', 0, 1_000_000)
    if now_ms < clock_ms:
        raise ValueError('event time regressed')
    selection_records = []
    for memory in records:
        if type(memory) is not RecallMemory or type(memory.record) is not RecallRecord:
            raise ValueError('records must contain RecallMemory with RecallRecord')
        _kind(memory.kind)
        _integer(memory.created_ms, 'created_ms')
        _integer(memory.uses, 'uses', 0, MAX_USES)
        record = memory.record
        _integer(record.last_used_ms, 'last_used_ms')
        _integer(record.stability_ms, 'stability_ms', 1, MAX_STABILITY_MS)
        if not memory.created_ms <= record.last_used_ms <= clock_ms:
            raise ValueError('inconsistent history or clock anchor')
        selection_records.append(record)
    # Validates ALL records, even unused/pinned records and empty touch lists.
    select_recall(selection_records, '', now_ms=now_ms, seed=0, limit=0,
                  forgetfulness_permille=forgetfulness_permille)
    known = {record.id for record in selection_records}
    touched = set()
    for id in touch_ids:
        _text(id, MAX_ID_BYTES, 'touch id', identifier=True)
        if id in touched:
            raise ValueError('duplicate touch id')
        if id not in known:
            raise ValueError('unknown touch id')
        touched.add(id)
    output = []
    for memory in records:
        record = replace(memory.record, tags=tuple(memory.record.tags))
        uses = memory.uses
        if record.id in touched:
            elapsed = min(_U64, (now_ms - record.last_used_ms) * forgetfulness_permille // 1000)
            chance = PPM if record.pinned else chance_ppm(elapsed, record.stability_ms)
            grown = record.stability_ms * (PPM + 15 * (PPM - chance)) // PPM
            record = replace(record, stability_ms=min(MAX_STABILITY_MS, grown), last_used_ms=now_ms)
            uses = min(MAX_USES, uses + 1)
        output.append(replace(memory, record=record, uses=uses))
    return RecallBatch(tuple(output), now_ms)

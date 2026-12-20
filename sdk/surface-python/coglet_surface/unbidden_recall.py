"""Opt-in unbidden lexical recall; no I/O, ambient reader or prompt injection.

The caller authorizes ALL records before calling and retains the returned state
only on success. No input is mutated, no wall time/global state is consulted, and
text is returned verbatim. Import this submodule explicitly. See UNBIDDEN_RECALL.md.
"""
from dataclasses import dataclass

from .recall_selection import (
    RecallRecord, RecallHit, select_recall, DAY_MS, MAX_RECORDS, MAX_ID_BYTES,
    MAX_TEXT_BYTES, MAX_QUERY_BYTES, MAX_TAGS, MAX_TAG_BYTES,
    _integer, _text, _sequence, _tags,
)

UNBIDDEN_MIN_SCORE = 2000
MAX_COOLDOWNS = MAX_RECORDS
MAX_OUTPUT_TEXT_BYTES = MAX_ID_BYTES + MAX_TEXT_BYTES
# Canonical snapshot upper bound: clock u64 + count u64 + each row's UTF-8 ID
# with u64 length prefix and u64 timestamp. This is a size bound, not a wire ABI.
MAX_SNAPSHOT_BYTES = 16 + MAX_COOLDOWNS * (8 + MAX_ID_BYTES + 8)


@dataclass(frozen=True, slots=True)
class Cooldown:
    """Caller-retained last successful selection of one record."""
    id: str
    last_unbidden_ms: int


@dataclass(frozen=True, slots=True)
class UnbiddenState:
    """Immutable, caller-owned snapshot. Rows must have unique IDs.

    Rows may outlive the supplied record batch. Explicitly remove obsolete rows
    before calling to reclaim capacity; doing so also discards their cooldown.
    Equal event times are valid. No-result successes still advance clock_ms.
    """
    clock_ms: int = 0
    cooldowns: tuple[Cooldown, ...] = ()


@dataclass(frozen=True, slots=True)
class UnbiddenResult:
    hit: RecallHit | None
    next_state: UnbiddenState


def select_unbidden(
    records: list[RecallRecord] | tuple[RecallRecord, ...],
    perception: str,
    *,
    state: UnbiddenState,
    now_ms: int,
    seed: int,
    cooldown_ms: int,
    tags: tuple[str, ...] | list[str] = (),
    forgetfulness_permille: int = 1000,
) -> UnbiddenResult:
    """Propose at most one extra record and a new snapshot, or raise ValueError.

    Cooldown equality is eligible; zero cooldown permits equal-time reuse.
    Score >=2000, seeded chance and ID ties match the memory SDK's lexical
    subset. Uses/stability, embeddings, rendering and authority are caller-owned,
    not updated/inferred here. Each candidate's last_used_ms must be <=now_ms.
    Full raw input, snapshot and worst-case output capacity are validated before
    ranking. If the snapshot is full and ANY supplied ID lacks a cooldown row,
    refuse conservatively even if it might not win. No partial result on refusal.
    Caller must serialize access to mutable record/tag containers during a call.
    """
    _sequence(records, MAX_RECORDS, 'records')
    _text(perception, MAX_QUERY_BYTES, 'perception')
    _sequence(tags, MAX_TAGS, 'perception tags')
    _integer(now_ms, 'now_ms')
    _integer(seed, 'seed')
    _integer(cooldown_ms, 'cooldown_ms')
    _integer(forgetfulness_permille, 'forgetfulness_permille', 0, 1_000_000)
    if type(state) is not UnbiddenState:
        raise ValueError('state must be UnbiddenState')
    _integer(state.clock_ms, 'clock_ms')
    if now_ms < state.clock_ms:
        raise ValueError('event time regressed')
    if type(state.cooldowns) is not tuple or len(state.cooldowns) > MAX_COOLDOWNS:
        raise ValueError('cooldowns must be a bounded tuple')
    prior = {}
    for row in state.cooldowns:
        if type(row) is not Cooldown:
            raise ValueError('invalid cooldown row')
        _text(row.id, MAX_ID_BYTES, 'cooldown id', identifier=True)
        _integer(row.last_unbidden_ms, 'last_unbidden_ms')
        if row.last_unbidden_ms > state.clock_ms or row.id in prior:
            raise ValueError('future or duplicate cooldown')
        prior[row.id] = row.last_unbidden_ms
    for tag in tags:
        _text(tag, MAX_TAG_BYTES, 'perception tag')
    ids = set()
    for record in records:
        if type(record) is not RecallRecord:
            raise ValueError('records must contain RecallRecord values')
        _text(record.id, MAX_ID_BYTES, 'id', identifier=True)
        if record.id in ids:
            raise ValueError('duplicate record id')
        ids.add(record.id)
        _text(record.text, MAX_TEXT_BYTES, 'record text')
        if not record.text:
            raise ValueError('record text must not be empty')
        _sequence(record.tags, MAX_TAGS, 'record tags')
        for tag in record.tags:
            _text(tag, MAX_TAG_BYTES, 'record tag')
        _integer(record.weight_permille, 'weight_permille', 1, 100_000)
        _integer(record.last_used_ms, 'last_used_ms')
        _integer(record.stability_ms, 'stability_ms')
        if type(record.pinned) is not bool or record.last_used_ms > now_ms:
            raise ValueError('invalid pinned flag or event time regressed')
    if len(prior) == MAX_COOLDOWNS and ids.difference(prior):
        raise ValueError('no capacity for proposed cooldown snapshot')
    # Semantic tag validation is bounded by the raw sizes checked above. Do it
    # for suppressed/unmatched records too, before invoking the scoring helper.
    _tags(tags)
    for record in records:
        _tags(record.tags)
    eligible = [r for r in records if r.id not in prior
                or now_ms - prior[r.id] >= cooldown_ms]
    hits = select_recall(eligible, perception, now_ms=now_ms, seed=seed,
                         tags=tags, limit=1,
                         forgetfulness_permille=forgetfulness_permille)
    hit = hits[0] if hits and hits[0].score >= UNBIDDEN_MIN_SCORE else None
    if hit is not None:
        prior[hit.id] = now_ms
    proposed = UnbiddenState(now_ms, tuple(Cooldown(key, prior[key]) for key in sorted(prior)))
    return UnbiddenResult(hit, proposed)

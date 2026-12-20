"""Pure ADVISORY presentation views over caller-authorized memory metadata.

NOT an authorization boundary. Authorize ALL supplied input before calling,
including excluded records. Returned IDs do not grant private-memory access.
No reads, grants, persistence, network, models, clocks or global state occur.
Import this opt-in submodule directly; payload lookup remains caller-owned.
"""
from dataclasses import dataclass
from enum import Enum

MAX_RECORDS = 2048
MAX_GROUPS = 64
MAX_WITNESSES = 64
MAX_MEMBERS = 64
MAX_ID_BYTES = 128


class MemoryViewSharing(Enum):
    SHARED = 'shared'
    PER_CHARACTER = 'per_character'


@dataclass(frozen=True, slots=True)
class MemoryViewRecord:
    """Already-authorized metadata; writer implicitly counts as a witness."""
    id: str
    writer_id: str
    witness_ids: tuple[str, ...] | list[str] = ()


@dataclass(frozen=True, slots=True)
class MemoryViewGroup:
    """Fresh current membership, not a retained knowledge cache."""
    id: str
    sharing: MemoryViewSharing
    member_ids: tuple[str, ...] | list[str] = ()


def _id(value: str) -> str:
    # Check character count before UTF-8 allocation. Reject non-plain strings,
    # surrogate code points, C0/C1 controls; do not normalize or case-fold.
    if type(value) is not str or not value or len(value) > MAX_ID_BYTES:
        raise ValueError('invalid ID')
    try:
        size = len(value.encode('utf-8'))
    except UnicodeEncodeError:
        raise ValueError('invalid UTF-8 ID') from None
    if size > MAX_ID_BYTES or any(ord(c) < 32 or 127 <= ord(c) <= 159 for c in value):
        raise ValueError('invalid ID')
    return value


def _sequence(value: list | tuple, maximum: int) -> None:
    if type(value) not in (list, tuple) or len(value) > maximum:
        raise ValueError('expected bounded plain list or tuple')


def _ids(values: list[str] | tuple[str, ...], maximum: int) -> set[str]:
    _sequence(values, maximum)
    result = set()
    for value in values:
        key = _id(value)
        if key in result:
            raise ValueError('duplicate ID in collection')
        result.add(key)
    return result


def project_memory_view(
    records: list[MemoryViewRecord] | tuple[MemoryViewRecord, ...],
    reader_id: str,
    *,
    groups: list[MemoryViewGroup] | tuple[MemoryViewGroup, ...] = (),
) -> tuple[str, ...]:
    """Return deterministic raw-UTF-8-sorted IDs, never modifying caller data.

    Include own witnessed records (including writer), or records witnessed by
    a member of a current Shared group containing the reader. PerCharacter
    never broadens. Sharing is one-hop, never transferring witness sets.
    Reproject after departure: own witnessing remains, group-only knowledge
    disappears unless another current Shared group independently supplies it.

    Whole-input validation precedes output, including unused groups/excluded
    records. Bounds are fixed and inclusive: 2048 records, 64 groups, 64 members
    per group, 64 effective witnesses per record INCLUDING writer, 128 UTF-8
    bytes per nonempty control-free ID. Writer may appear once explicitly.
    Duplicates within each ID collection refuse with ValueError; identifiers
    may recur across collections. Types must be exact dataclasses, Enum, str,
    list/tuple (no subclasses, iterators, sets, bool or numeric coercion).
    Callers must serialize concurrent access to mutable input containers.
    No input or output is retained; managing previously rendered caches is
    caller-owned. Recall selection and rendering remain separate operations.
    """
    _sequence(records, MAX_RECORDS)
    _sequence(groups, MAX_GROUPS)
    reader = _id(reader_id)
    record_ids = set()
    validated = []
    for record in records:
        if type(record) is not MemoryViewRecord:
            raise ValueError('expected MemoryViewRecord')
        identifier = _id(record.id)
        if identifier in record_ids:
            raise ValueError('duplicate record ID')
        record_ids.add(identifier)
        writer = _id(record.writer_id)
        witnesses = _ids(record.witness_ids, MAX_WITNESSES)
        witnesses.add(writer)
        if len(witnesses) > MAX_WITNESSES:
            raise ValueError('too many effective witnesses')
        validated.append((identifier, witnesses))
    group_ids = set()
    shared_peers = set()
    for group in groups:
        if type(group) is not MemoryViewGroup:
            raise ValueError('expected MemoryViewGroup')
        identifier = _id(group.id)
        if identifier in group_ids:
            raise ValueError('duplicate group ID')
        group_ids.add(identifier)
        if type(group.sharing) is not MemoryViewSharing:
            raise ValueError('expected MemoryViewSharing')
        members = _ids(group.member_ids, MAX_MEMBERS)
        if group.sharing is MemoryViewSharing.SHARED and reader in members:
            shared_peers.update(members)
    return tuple(sorted(
        (identifier for identifier, witnesses in validated
         if reader in witnesses or not witnesses.isdisjoint(shared_peers)),
        key=lambda identifier: identifier.encode('utf-8'),
    ))

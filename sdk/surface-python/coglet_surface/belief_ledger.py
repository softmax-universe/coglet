"""Opt-in caller-owned belief history; unrelated to Surface's operation Ledger.

No I/O, clocks, callbacks, authentication or truth inference. Import directly from
``coglet_surface.belief_ledger``. The caller serializes access, evaluates checks
against the proposed history externally, and owns plaintext snapshot persistence.
See sdk/memory/BELIEF.md for the timed local contract (not the guest API).
"""
from __future__ import annotations

import json
from dataclasses import asdict, dataclass, replace
from enum import Enum
from typing import NoReturn

MAX_RECORDS = 256
MAX_EDGES = 512
MAX_ID_BYTES = 128
MAX_PAYLOAD_BYTES = 4096
MAX_RESULT_BYTES = 1024
MAX_RESULTS = 4096
MAX_SNAPSHOT_BYTES = 1 << 20
_MAX_TIME = (1 << 64) - 1


class ErrorKind(str, Enum):
    LIMIT = 'Limit'
    INVALID = 'Invalid'
    DUPLICATE = 'Duplicate'
    MISSING_ENDPOINT = 'MissingEndpoint'
    CYCLE = 'Cycle'
    CASH_OUT_REQUIRED = 'CashOutRequired'
    CASH_OUT_FAILED = 'CashOutFailed'
    SNAPSHOT = 'Snapshot'


class BeliefError(ValueError):
    """Typed refusal; append never changes state on failure."""

    def __init__(self, kind: ErrorKind, detail: str):
        self.kind, self.detail = kind, detail
        super().__init__(f'{kind.value}: {detail}')


class Relation(str, Enum):
    SUPERSEDES = 'Supersedes'
    REFUTES = 'Refutes'
    CONFLICTS = 'Conflicts'


class Abstention(str, Enum):
    IDENTITY_REQUIRED = 'IdentityRequired'
    NO_EVIDENCE = 'NoEvidence'
    CONFLICT = 'Conflict'


@dataclass(frozen=True, slots=True)
class Verification:
    """Caller-defined check label and exact nonempty expected result, not code."""

    check: str
    expected: str


@dataclass(frozen=True, slots=True)
class Observation:
    """Immutable provenance; source attribution does not authenticate the caller."""

    id: str
    entity: str
    predicate: str
    value: str
    source: str
    observed_at: int
    verified: Verification | None = None


@dataclass(frozen=True, slots=True)
class Edge:
    from_id: str
    to: str
    relation: Relation
    effective_at: int


@dataclass(frozen=True, slots=True)
class CashOut:
    claim: str
    check: str
    result: str


@dataclass(frozen=True, slots=True)
class Batch:
    """Must add observations or edges; lists/tuples are copied on append."""

    observations: tuple[Observation, ...] | list[Observation] = ()
    edges: tuple[Edge, ...] | list[Edge] = ()
    cash_out: tuple[CashOut, ...] | list[CashOut] = ()


@dataclass(frozen=True, slots=True)
class Resolution:
    """Agreeing observations, or abstention with all sorted conflict candidates."""

    observations: tuple[Observation, ...] = ()
    abstain: Abstention | None = None
    candidates: tuple[str, ...] = ()


@dataclass(frozen=True, slots=True)
class Density:
    conflicting: int = 0
    active: int = 0

    def per_100(self) -> float:
        return 100 * self.conflicting / self.active if self.active else 0.0


def _fail(kind: ErrorKind, detail: str) -> NoReturn:
    raise BeliefError(kind, detail)


def _text(value: object, limit: int = MAX_ID_BYTES) -> None:
    if type(value) is not str:
        _fail(ErrorKind.INVALID, 'text type')
    try:
        size = len(value.encode('utf-8'))
    except UnicodeEncodeError:
        _fail(ErrorKind.INVALID, 'Unicode')
    if not 0 < size <= limit:
        _fail(ErrorKind.INVALID, 'text bytes')


def _time(value: object) -> None:
    if type(value) is not int or not 0 <= value <= _MAX_TIME:
        _fail(ErrorKind.INVALID, 'logical time')


def _items(value: object, cls: type, limit: int) -> tuple:
    if type(value) not in (list, tuple):
        _fail(ErrorKind.INVALID, 'batch sequence')
    if len(value) > limit:
        _fail(ErrorKind.LIMIT, 'count')
    if any(type(item) is not cls for item in value):
        _fail(ErrorKind.INVALID, 'batch record')
    assert isinstance(value, (list, tuple))  # narrowed after exact-type validation
    return tuple(_clone(item) for item in value)


def _clone(item):
    if type(item) is Observation and type(item.verified) is Verification:
        return replace(item, verified=replace(item.verified))
    return replace(item)


def _graph(observations: tuple, edges: tuple) -> dict:
    claims = {}
    for c in observations:
        for s in (c.id, c.entity, c.predicate, c.source):
            _text(s)
        _text(c.value, MAX_PAYLOAD_BYTES)
        _time(c.observed_at)
        if c.verified is not None:
            if type(c.verified) is not Verification:
                _fail(ErrorKind.INVALID, 'verification')
            _text(c.verified.check)
            _text(c.verified.expected, MAX_RESULT_BYTES)
        if c.id in claims:
            _fail(ErrorKind.DUPLICATE, 'observation')
        claims[c.id] = c
    seen, children = set(), {id: [] for id in claims}
    degrees = dict.fromkeys(claims, 0)
    for e in edges:
        _text(e.from_id)
        _text(e.to)
        _time(e.effective_at)
        if type(e.relation) is not Relation:
            _fail(ErrorKind.INVALID, 'relation')
        if e.from_id not in claims or e.to not in claims:
            _fail(ErrorKind.MISSING_ENDPOINT, 'edge')
        a, b = claims[e.from_id], claims[e.to]
        if (a.id == b.id or (a.entity, a.predicate) != (b.entity, b.predicate)
                or e.effective_at < max(a.observed_at, b.observed_at)):
            _fail(ErrorKind.INVALID, 'edge scope/time')
        pair = (e.from_id, e.to)
        if e.relation is Relation.CONFLICTS:
            pair = tuple(sorted(pair))
        key = (e.relation, *pair)
        if key in seen:
            _fail(ErrorKind.DUPLICATE, 'edge')
        seen.add(key)
        if e.relation is not Relation.CONFLICTS:
            children[e.from_id].append(e.to)
            degrees[e.to] += 1
    ready = [id for id, n in degrees.items() if n == 0]
    visited = 0
    while ready:
        id = ready.pop()
        visited += 1
        for child in children[id]:
            degrees[child] -= 1
            if degrees[child] == 0:
                ready.append(child)
    if visited != len(claims):
        _fail(ErrorKind.CYCLE, 'retirement')
    return claims


def _retired(edges: tuple, at: int) -> set[str]:
    # Independent of whether the retiring endpoint itself is still active.
    return {e.to for e in edges
            if e.relation is not Relation.CONFLICTS and e.effective_at <= at}


def _encode(batches: tuple[Batch, ...]) -> bytes:
    history = []
    for b in batches:
        row = asdict(b)
        row['edges'] = [dict(zip(('from', 'to', 'relation', 'effective_at'),
                                (e.from_id, e.to, e.relation.value, e.effective_at)))
                        for e in b.edges]
        history.append(row)
    data = json.dumps({'version': 1, 'batches': history}, ensure_ascii=False,
                      separators=(',', ':'), allow_nan=False).encode('utf-8')
    if len(data) > MAX_SNAPSHOT_BYTES:
        _fail(ErrorKind.LIMIT, 'snapshot bytes')
    return data


class BeliefLedger:
    """Bounded append-only local history. No timestamp winner or alias inference.

    All accepted data and returned records are immutable, detached from mutable
    batch containers. Copies via copy.copy are independent on subsequent append.
    Reads use the current declared logical history, not append-time knowledge.
    """

    def __init__(self) -> None:
        self._batches: tuple[Batch, ...] = ()
        self._observations: tuple[Observation, ...] = ()
        self._edges: tuple[Edge, ...] = ()
        self._results = 0
        self._snapshot = _encode(())

    def observations(self) -> tuple[Observation, ...]:
        return tuple(_clone(c) for c in self._observations)

    def edges(self) -> tuple[Edge, ...]:
        return tuple(_clone(e) for e in self._edges)

    def append(self, batch: Batch) -> None:
        """Validate the whole proposal, then commit once. Never execute a check.

        New verified claims always need passing cash-out. Old verified claims
        need passing results unless explicitly retired anywhere in proposed
        history, including future-effective retirement. Conflicts do not waive.
        """
        if type(batch) is not Batch:
            _fail(ErrorKind.INVALID, 'batch')
        b = Batch(_items(batch.observations, Observation, MAX_RECORDS - len(self._observations)),
                  _items(batch.edges, Edge, MAX_EDGES - len(self._edges)),
                  _items(batch.cash_out, CashOut, MAX_RESULTS - self._results))
        if not b.observations and not b.edges:
            _fail(ErrorKind.INVALID, 'empty mutation')
        observations = self._observations + tuple(b.observations)
        edges = self._edges + tuple(b.edges)
        claims = _graph(observations, edges)
        results = {}
        for r in b.cash_out:
            _text(r.claim)
            _text(r.check)
            _text(r.result, MAX_RESULT_BYTES)
            if r.claim in results:
                _fail(ErrorKind.DUPLICATE, 'cash-out')
            c = claims.get(r.claim)
            if c is None or c.verified is None or c.verified.check != r.check:
                _fail(ErrorKind.INVALID, 'cash-out claim/check')
            results[r.claim] = r.result
        retired = _retired(edges, _MAX_TIME)
        new = {c.id for c in b.observations}
        for c in observations:
            if c.verified is not None and (c.id in new or c.id not in retired):
                if c.id not in results:
                    _fail(ErrorKind.CASH_OUT_REQUIRED, c.id)
                if results[c.id] != c.verified.expected:
                    _fail(ErrorKind.CASH_OUT_FAILED, c.id)
        batches = self._batches + (b,)
        snapshot = _encode(batches)
        self._batches, self._observations, self._edges, self._results, self._snapshot = (
            batches, observations, edges, self._results + len(b.cash_out), snapshot)

    def _active(self, at: int) -> tuple[Observation, ...]:
        _time(at)
        retired = _retired(self._edges, at)
        return tuple(sorted((c for c in self._observations
                             if c.observed_at <= at and c.id not in retired), key=lambda c: c.id))

    def _conflicts(self, active: tuple, at: int) -> set[str]:
        explicit = {frozenset((e.from_id, e.to)) for e in self._edges
                    if e.relation is Relation.CONFLICTS and e.effective_at <= at}
        conflicts = set()
        for i, a in enumerate(active):
            for b in active[i + 1:]:
                if ((a.entity, a.predicate) == (b.entity, b.predicate)
                        and (a.value != b.value or frozenset((a.id, b.id)) in explicit)):
                    conflicts.update((a.id, b.id))
        return conflicts

    def resolve(self, entity: str | None, predicate: str, at: int) -> Resolution:
        """Exact identity only. None/empty identity explicitly requests abstention."""
        _time(at)
        _text(predicate)
        if entity is None or (type(entity) is str and entity == ''):
            return Resolution(abstain=Abstention.IDENTITY_REQUIRED)
        _text(entity)
        active = tuple(c for c in self._active(at)
                       if (c.entity, c.predicate) == (entity, predicate))
        if not active:
            return Resolution(abstain=Abstention.NO_EVIDENCE)
        if self._conflicts(active, at):
            return Resolution(abstain=Abstention.CONFLICT, candidates=tuple(c.id for c in active))
        return Resolution(observations=tuple(_clone(c) for c in active))

    def contradiction_density(self, at: int) -> Density:
        active = self._active(at)
        return Density(len(self._conflicts(active, at)), len(active))

    def snapshot(self) -> bytes:
        """Deterministic version-1 private plaintext; no I/O or authentication."""
        return self._snapshot

    @classmethod
    def reload(cls, data: bytes) -> BeliefLedger:
        """Bound bytes before decoding, then replay; never return partial state."""
        if type(data) is not bytes:
            _fail(ErrorKind.SNAPSHOT, 'bytes required')
        if len(data) > MAX_SNAPSHOT_BYTES:
            _fail(ErrorKind.LIMIT, 'snapshot bytes')
        try:
            doc = json.loads(data.decode('utf-8'), object_pairs_hook=_unique,
                             parse_constant=_bad_constant)
            _shape(doc, ('version', 'batches'))
            if type(doc['version']) is not int or doc['version'] != 1:
                _fail(ErrorKind.SNAPSHOT, 'version')
            batches = _array(doc['batches'], MAX_RECORDS + MAX_EDGES)
            ledger = cls()
            for raw in batches:
                _shape(raw, ('observations', 'edges', 'cash_out'))
                observations = []
                for c in _array(raw['observations'], MAX_RECORDS):
                    _shape(c, ('id', 'entity', 'predicate', 'value', 'source', 'observed_at', 'verified'))
                    v = c['verified']
                    if v is not None:
                        _shape(v, ('check', 'expected'))
                        v = Verification(**v)
                    observations.append(Observation(**{**c, 'verified': v}))
                edges = []
                for e in _array(raw['edges'], MAX_EDGES):
                    _shape(e, ('from', 'to', 'relation', 'effective_at'))
                    edges.append(Edge(e['from'], e['to'], Relation(e['relation']), e['effective_at']))
                results = []
                for r in _array(raw['cash_out'], MAX_RESULTS):
                    _shape(r, ('claim', 'check', 'result'))
                    results.append(CashOut(**r))
                ledger.append(Batch(observations, edges, results))
            return ledger
        except BeliefError:
            raise
        except (ValueError, TypeError, RecursionError) as exc:
            raise BeliefError(ErrorKind.SNAPSHOT, 'decode') from exc


def _unique(pairs: list) -> dict:
    result = {}
    for k, v in pairs:
        if k in result:
            _fail(ErrorKind.SNAPSHOT, 'duplicate field')
        result[k] = v
    return result


def _bad_constant(value: str) -> None:
    _fail(ErrorKind.SNAPSHOT, 'non-JSON number')


def _shape(value: object, fields: tuple) -> None:
    if type(value) is not dict or set(value) != set(fields):
        _fail(ErrorKind.SNAPSHOT, 'fields')


def _array(value: object, limit: int) -> list:
    if type(value) is not list or len(value) > limit:
        _fail(ErrorKind.SNAPSHOT, 'array')
    return value

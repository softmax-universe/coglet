"""Opt-in, caller-owned prompt catalog projection; never execution authority.

Import this module directly. It neither reads the live adapter catalog nor changes
validation/transport/grants. IDs are tool names. Schema bytes are opaque UTF-8
text, pinned by SHA-256, not parsed or reserialized. Prompt JSON carries that text
as a string; expansion returns the original bytes. Accounting is encoded bytes,
not tokens, provider cache hits, cost, or latency.

A complete history covers the entire caller-selected [start, through] window
(inclusive). Only zero-use, eligible tools in that window may be deferred. The
caller must supply the previous logical time across calls; no hidden clock or
mutable session state is retained. Incomplete history keeps every schema full.
"""
from dataclasses import dataclass
import hashlib
import json
import re


@dataclass(frozen=True)
class Limits:
    max_tools: int = 256
    max_invocations: int = 4096
    max_requested: int = 256
    max_id_bytes: int = 256
    max_schema_bytes: int = 262144
    max_catalog_bytes: int = 1048576
    max_history_bytes: int = 1048576
    max_request_bytes: int = 65536
    max_output_bytes: int = 2097152


@dataclass(frozen=True)
class Tool:
    tool_id: str
    schema: bytes
    schema_sha256: str
    eligible: bool = True


@dataclass(frozen=True)
class Identity:
    catalog_id: str
    revision: int
    sha256: str


@dataclass(frozen=True)
class GrantedCatalog:
    identity: Identity
    tools: tuple[Tool, ...]

    @classmethod
    def from_tools(cls, catalog_id, revision, tools, *, limits=Limits()):
        """Pin an ordered supplied catalog; this does not confer any grant."""
        _limits(limits)
        _text(catalog_id, limits)
        _time(revision)
        snapshot = _tools(tools, limits)
        encoded = _catalog_bytes(catalog_id, revision, snapshot, limits)
        return cls(Identity(catalog_id, revision, _sha(encoded)), snapshot)


@dataclass(frozen=True)
class Invocation:
    tool_id: str
    logical_time: int


@dataclass(frozen=True)
class History:
    identity: Identity
    start: int
    through: int
    complete: bool
    invocations: tuple[Invocation, ...] = ()


@dataclass(frozen=True)
class Request:
    identity: Identity
    tool_ids: tuple[str, ...] = ()


@dataclass(frozen=True)
class Entry:
    tool_id: str
    schema: bytes | None  # None is a names-only deferred stub.


@dataclass(frozen=True)
class Projection:
    identity: Identity
    logical_time: int
    entries: tuple[Entry, ...]
    encoded: bytes
    full_encoded_bytes: int
    projected_encoded_bytes: int

    @property
    def omitted_encoded_bytes(self):
        return self.full_encoded_bytes - self.projected_encoded_bytes


@dataclass(frozen=True)
class Expansion:
    identity: Identity
    entries: tuple[Entry, ...]
    encoded: bytes
    encoded_bytes: int
    schema_bytes: int


def _sha(raw):
    return hashlib.sha256(raw).hexdigest()


def _limits(limits):
    if type(limits) is not Limits:
        raise ValueError('expected Limits')
    # Hard ceilings keep even caller-customized limits finite and bounded.
    for field in limits.__dataclass_fields__:
        value = getattr(limits, field)
        if type(value) is not int or not 1 <= value <= 16777216:
            raise ValueError('invalid finite limit')


def _time(value):
    if type(value) is not int or not 0 <= value < 2**64:
        raise ValueError('invalid logical time/revision')


def _text(value, limits):
    if type(value) is not str or not value or len(value) > limits.max_id_bytes:
        raise ValueError('invalid ID')
    try:
        raw = value.encode('utf-8')
    except UnicodeError as exc:
        raise ValueError('invalid ID encoding') from exc
    if len(raw) > limits.max_id_bytes:
        raise ValueError('ID byte limit')


def _sequence(value, limit):
    if type(value) not in (tuple, list) or len(value) > limit:
        raise ValueError('sequence cardinality limit')
    return tuple(value)


def _bounded_encode(value, limit):
    # Bound incrementally: JSON escaping can expand supplied text up to 6x.
    result = bytearray()
    encoder = json.JSONEncoder(ensure_ascii=False, separators=(',', ':'), sort_keys=True)
    for chunk in encoder.iterencode(value):
        raw = chunk.encode('utf-8')
        if len(result) + len(raw) > limit:
            raise ValueError('encoded byte limit')
        result.extend(raw)
    return bytes(result)


def _tools(tools, limits):
    snapshot = _sequence(tools, limits.max_tools)
    seen = set()
    total = 0
    for tool in snapshot:
        if type(tool) is not Tool:
            raise ValueError('expected Tool')
        _text(tool.tool_id, limits)
        if tool.tool_id in seen:
            raise ValueError('duplicate tool ID')
        seen.add(tool.tool_id)
        if (type(tool.schema) is not bytes or not tool.schema
                or len(tool.schema) > limits.max_schema_bytes):
            raise ValueError('schema byte limit')
        total += len(tool.schema)
        if total > limits.max_catalog_bytes:
            raise ValueError('catalog byte limit')
        try:
            tool.schema.decode('utf-8')
        except UnicodeError as exc:
            raise ValueError('schema must be UTF-8 text') from exc
        if (type(tool.schema_sha256) is not str
                or not re.fullmatch('[0-9a-f]{64}', tool.schema_sha256)
                or _sha(tool.schema) != tool.schema_sha256 or type(tool.eligible) is not bool):
            raise ValueError('schema pin/eligibility mismatch')
    return snapshot


def _catalog_bytes(catalog_id, revision, tools, limits):
    return _bounded_encode(dict(catalog_id=catalog_id, revision=revision,
        tools=[dict(name=t.tool_id, schema=t.schema.decode('utf-8'),
                    sha256=t.schema_sha256, eligible=t.eligible) for t in tools]),
        limits.max_catalog_bytes)


def _catalog(catalog, limits):
    _limits(limits)
    if type(catalog) is not GrantedCatalog or type(catalog.identity) is not Identity:
        raise ValueError('expected supplied granted catalog')
    identity = catalog.identity
    _text(identity.catalog_id, limits)
    _time(identity.revision)
    tools = _tools(catalog.tools, limits)
    if type(identity.sha256) is not str or _sha(_catalog_bytes(
            identity.catalog_id, identity.revision, tools, limits)) != identity.sha256:
        raise ValueError('catalog identity mismatch')
    return tools


def _same_identity(candidate, expected, limits):
    if type(candidate) is not Identity:
        raise ValueError('expected catalog identity')
    _text(candidate.catalog_id, limits)
    _time(candidate.revision)
    if (type(candidate.sha256) is not str or candidate != expected):
        raise ValueError('catalog identity/revision mismatch')


def _request(request, identity, known, limits):
    if type(request) is not Request:
        raise ValueError('request catalog identity/revision mismatch')
    _same_identity(request.identity, identity, limits)
    ids = _sequence(request.tool_ids, limits.max_requested)
    seen = set()
    for tool_id in ids:
        _text(tool_id, limits)
        if tool_id not in known or tool_id in seen:
            raise ValueError('unknown/duplicate requested ID')
        seen.add(tool_id)
    _bounded_encode(list(ids), limits.max_request_bytes)
    return seen


def _prompt(entries, limit):
    return _bounded_encode([dict(name=e.tool_id) if e.schema is None else
        dict(name=e.tool_id, schema=e.schema.decode('utf-8')) for e in entries], limit)


def project(catalog, history, request, *, logical_time, previous_logical_time,
            limits=Limits()):
    """Validate everything atomically, then return an immutable projection.

    previous_logical_time is None only for the first call. Repeated invocations
    of a tool are valid; catalog and requested IDs must each be unique. Catalog
    order is retained, independently of request order. Nothing is published or
    mutated on refusal (including output-byte-limit refusals).
    """
    tools = _catalog(catalog, limits)
    _time(logical_time)
    if previous_logical_time is not None:
        _time(previous_logical_time)
        if logical_time < previous_logical_time:
            raise ValueError('logical time regression')
    known = {t.tool_id for t in tools}
    requested = _request(request, catalog.identity, known, limits)
    if type(history) is not History or type(history.complete) is not bool:
        raise ValueError('invalid history')
    _same_identity(history.identity, catalog.identity, limits)
    _time(history.start)
    _time(history.through)
    if not history.start <= history.through == logical_time:
        raise ValueError('history window does not cover projection time')
    events = _sequence(history.invocations, limits.max_invocations)
    used = set()
    previous = history.start
    encoded_events = []
    for event in events:
        if type(event) is not Invocation:
            raise ValueError('expected Invocation')
        _text(event.tool_id, limits)
        _time(event.logical_time)
        if event.tool_id not in known or not previous <= event.logical_time <= history.through:
            raise ValueError('unknown invoked ID or time regression')
        previous = event.logical_time
        used.add(event.tool_id)
        encoded_events.append(dict(name=event.tool_id, logical_time=event.logical_time))
    _bounded_encode(dict(start=history.start, through=history.through,
                         complete=history.complete, invocations=encoded_events),
                    limits.max_history_bytes)
    full = tuple(Entry(t.tool_id, t.schema) for t in tools)
    entries = tuple(Entry(t.tool_id, None if history.complete and t.eligible
                         and t.tool_id not in used | requested else t.schema) for t in tools)
    full_encoded = _prompt(full, limits.max_output_bytes)
    encoded = _prompt(entries, limits.max_output_bytes)
    return Projection(catalog.identity, logical_time, entries, encoded,
                      len(full_encoded), len(encoded))


def expand(catalog, request, *, limits=Limits()):
    """Return original exact pinned schema bytes for explicit requested IDs.

    This is presentation only, not a dispatcher or authorization decision. A
    projection need not be trusted or retained: pins/identity are revalidated.
    """
    tools = _catalog(catalog, limits)
    requested = _request(request, catalog.identity, {t.tool_id for t in tools}, limits)
    entries = tuple(Entry(t.tool_id, t.schema) for t in tools if t.tool_id in requested)
    encoded = _prompt(entries, limits.max_output_bytes)
    return Expansion(catalog.identity, entries, encoded, len(encoded),
                     sum(len(t.schema) for t in tools if t.tool_id in requested))

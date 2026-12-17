"""Bounded, offline accounting of caller-supplied tool schema token counts.

Import this submodule directly. Nothing reads traces, tokenizes schemas, calls a
provider, changes grants/history/projections, or automatically defers tools.
Unused supplied counts are NOT measured provider savings (always unknown here).
"""
from dataclasses import dataclass, fields
import re
from typing import NoReturn

MAX_REQUESTS = 10_000
MAX_TOOLS_PER_REQUEST = 128
MAX_INVOCATIONS_PER_REQUEST = 256
MAX_DISTINCT_TOOLS = 10_000
MAX_TIME = 9_007_199_254_740_991
MAX_SCHEMA_TOKENS = 1_000_000_000
MAX_TOTAL = (1 << 63) - 1
ACCOUNTING_BASIS = "caller_supplied_schema_token_counts"

__all__ = [
    "CatalogEntry", "Invocation", "Request", "Observation", "Window", "Counts",
    "ToolRow", "Report", "ToolOverheadRefused", "account_tool_overhead",
    "MAX_REQUESTS", "MAX_TOOLS_PER_REQUEST", "MAX_INVOCATIONS_PER_REQUEST",
    "MAX_DISTINCT_TOOLS", "MAX_TIME", "MAX_SCHEMA_TOKENS", "MAX_TOTAL",
    "ACCOUNTING_BASIS",
]


class ToolOverheadRefused(ValueError):
    """Invalid, incomplete, inconsistent or oversized input; no partial report."""


@dataclass(frozen=True)
class CatalogEntry:
    """Stable version identity; change tool_id when its schema count changes."""
    tool_id: str
    schema_tokens: int


@dataclass(frozen=True)
class Invocation:
    """One call; invocation_id must be unique across the entire observation."""
    invocation_id: str
    tool_id: str


@dataclass(frozen=True)
class Request:
    """Complete catalog/calls; both completeness flags must be exactly True.

    Containers must be lists or tuples, not streams. Callers must serialize any
    mutation of input containers with accounting. Repeated calls are preserved.
    """
    request_id: str
    time: int
    catalog_complete: bool
    invocations_complete: bool
    tools: tuple[CatalogEntry, ...] | list[CatalogEntry]
    invocations: tuple[Invocation, ...] | list[Invocation]


@dataclass(frozen=True)
class Observation:
    """One scope/count basis, with 1..10000 time-ordered requests (ties allowed)."""
    scope_id: str
    token_count_basis: str
    requests: tuple[Request, ...] | list[Request]


@dataclass(frozen=True)
class Window:
    """Start-inclusive/end-exclusive logical times, each in 0..MAX_TIME."""
    start_inclusive: int
    end_exclusive: int


@dataclass(frozen=True)
class Counts:
    exposures: int = 0
    invocations: int = 0
    requests_with_invocation: int = 0
    unused_exposures: int = 0
    supplied_schema_tokens: int = 0
    unused_supplied_schema_tokens: int = 0


@dataclass(frozen=True)
class ToolRow:
    tool_id: str
    schema_tokens: int
    counts: Counts


@dataclass(frozen=True)
class Report:
    """Detached immutable result; tools sorted by ASCII tool_id.

    No input digest is invented for in-memory records. A zero count is known;
    measured_provider_savings=None is unknown, including for empty windows.
    """
    scope_id: str
    token_count_basis: str
    window: Window
    validated_requests: int
    selected_requests: int
    tools: tuple[ToolRow, ...]
    totals: Counts
    accounting_basis: str = ACCOUNTING_BASIS
    measured_provider_savings: None = None


def _refuse() -> NoReturn:
    raise ToolOverheadRefused(
        "invalid, incomplete, inconsistent, oversized input or total overflow"
    )


def _integer(value: int, maximum: int) -> None:
    if type(value) is not int or not 0 <= value <= maximum:
        _refuse()


def _identity(value: str) -> None:
    if (type(value) is not str or not 1 <= len(value) <= 128
            or re.fullmatch(r"[A-Za-z0-9_.:-]+", value) is None):
        _refuse()


def _records(value: object, maximum: int) -> None:
    # Reject streams without iterating them, and bound before traversing records.
    if not isinstance(value, (tuple, list)):
        _refuse()
    if type(value) not in (tuple, list) or len(value) > maximum:
        _refuse()


def _add(left: Counts, right: Counts) -> Counts:
    values = {}
    for field in fields(Counts):
        a, b = getattr(left, field.name), getattr(right, field.name)
        _integer(a, MAX_TOTAL)
        _integer(b, MAX_TOTAL)
        if a > MAX_TOTAL - b:
            _refuse()
        values[field.name] = a + b
    return Counts(**values)


def account_tool_overhead(observation: Observation, window: Window) -> Report:
    """Validate the ENTIRE observation, then report the selected window.

    Exposure is counted once per catalog entry/request, not once per invocation.
    A tool invoked twice has two invocations but one request-with-invocation.
    Unused schema counts accrue only on requests without that tool's invocation;
    later use never erases earlier unused exposure. Zero-token tools still count.
    Refusal raises ToolOverheadRefused atomically; input is not mutated/retained.
    """
    if type(observation) is not Observation or type(window) is not Window:
        _refuse()
    _identity(observation.scope_id)
    _identity(observation.token_count_basis)
    _integer(window.start_inclusive, MAX_TIME)
    _integer(window.end_exclusive, MAX_TIME)
    if window.start_inclusive >= window.end_exclusive:
        _refuse()
    _records(observation.requests, MAX_REQUESTS)
    if not observation.requests:
        _refuse()

    request_ids, invocation_ids = set(), set()
    schema_counts: dict[str, int] = {}
    rows: dict[str, Counts] = {}
    selected = 0
    last_time = -1
    for request in observation.requests:
        if type(request) is not Request:
            _refuse()
        _identity(request.request_id)
        _integer(request.time, MAX_TIME)
        if (request.request_id in request_ids or request.time < last_time
                or request.catalog_complete is not True
                or request.invocations_complete is not True):
            _refuse()
        request_ids.add(request.request_id)
        last_time = request.time
        _records(request.tools, MAX_TOOLS_PER_REQUEST)
        _records(request.invocations, MAX_INVOCATIONS_PER_REQUEST)
        catalog: dict[str, int] = {}
        used: dict[str, int] = {}
        for tool in request.tools:
            if type(tool) is not CatalogEntry:
                _refuse()
            _identity(tool.tool_id)
            _integer(tool.schema_tokens, MAX_SCHEMA_TOKENS)
            if (tool.tool_id in catalog or (tool.tool_id in schema_counts
                    and schema_counts[tool.tool_id] != tool.schema_tokens)):
                _refuse()
            catalog[tool.tool_id] = tool.schema_tokens
            schema_counts[tool.tool_id] = tool.schema_tokens
            if len(schema_counts) > MAX_DISTINCT_TOOLS:
                _refuse()
        for call in request.invocations:
            if type(call) is not Invocation:
                _refuse()
            _identity(call.invocation_id)
            _identity(call.tool_id)
            if call.invocation_id in invocation_ids or call.tool_id not in catalog:
                _refuse()
            invocation_ids.add(call.invocation_id)
            used[call.tool_id] = used.get(call.tool_id, 0) + 1
        if not window.start_inclusive <= request.time < window.end_exclusive:
            continue
        selected += 1
        for tool_id, tokens in catalog.items():
            calls = used.get(tool_id, 0)
            delta = Counts(1, calls, int(calls > 0), int(calls == 0), tokens,
                           tokens if calls == 0 else 0)
            rows[tool_id] = _add(rows.get(tool_id, Counts()), delta)

    tools = tuple(ToolRow(key, schema_counts[key], rows[key]) for key in sorted(rows))
    totals = Counts()
    for row in tools:
        totals = _add(totals, row.counts)
    return Report(observation.scope_id, observation.token_count_basis,
                  Window(window.start_inclusive, window.end_exclusive),
                  len(observation.requests), selected, tools, totals)

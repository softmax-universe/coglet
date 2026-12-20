"""Opt-in, caller-owned hygiene for one think; no dispatch or provider calls.

Import this submodule directly. Keep the same Think across tool and repair turns.
Only constructing a new Think starts over. Call admit_tool BEFORE dispatch; an
admitted call stays reserved even if dispatch fails. Withhold accumulated replies
until check_reply accepts them; STOP is latched, not a recoverable refusal.

JSON profile: exact built-in null/bool/str/list/dict and integers in
[-2**63, 2**64-1]. Floats (including 1.0, NaN, infinity), Decimal, subclasses,
non-string keys and surrogate strings are refused. No numeric coercion occurs.
Use admit_tool_json for raw JSON: duplicate object keys and ALL decimal/exponent
number tokens are refused before conversion, including 1e0 and -0.0. Integer -0
is the same integer as 0. Objects sort recursively, arrays retain order, Unicode
is neither normalized nor case-folded, and bool/int/string stay distinct.

This is a serialized caller helper, not a thread-safe authority/security gate.
Callers must not mutate inputs concurrently. Refusals preserve budget/history;
parsing and validation are bounded independently of the caller's allocation.
"""
from dataclasses import dataclass
from enum import Enum
import json
from typing import Any

MAX_CALL_BYTES = 4096
MAX_CALLS = 64
MAX_HISTORY_BYTES = 32 * 1024
MAX_REPLY_BYTES = 4096
MAX_DEPTH = 16  # argument root is depth zero
MAX_NODES = 512  # argument values, including containers (keys aren't nodes)
MAX_REPEAT_BYTES = 32
REPEAT_COUNT = 3
MAX_WORK = (1 << 64) - 1
MIN_INTEGER = -(1 << 63)
MAX_INTEGER = (1 << 64) - 1


class Refused(ValueError):
    """A refusal with stable reason: duplicate_tool, limit, invalid_call, budget, stopped."""

    def __init__(self, reason: str):
        self.reason = reason
        super().__init__(reason)


class ReplyDecision(Enum):
    CONTINUE = "continue"
    STOP = "stop"


@dataclass(frozen=True)
class Recall:
    """Explicit empty recall rather than silence; result items remain caller-owned."""
    results: tuple

    @property
    def found_nothing(self) -> bool:
        return not self.results

    @property
    def message(self) -> str | None:
        return "Recall found nothing." if self.found_nothing else None


def _uint(value: int) -> None:
    if type(value) is not int or not 0 <= value <= MAX_WORK:
        raise Refused("invalid_call")


def _utf8(text: str, limit: int) -> bytes:
    if type(text) is not str:
        raise Refused("invalid_call")
    if len(text) > limit:  # reject before allocating an encoded copy
        raise Refused("limit")
    try:
        encoded = text.encode("utf-8")
    except UnicodeError:
        raise Refused("invalid_call") from None
    if len(encoded) > limit:
        raise Refused("limit")
    return encoded


def _canonical_key(tool: str, args: object) -> bytes:
    raw_bytes = len(_utf8(tool, MAX_CALL_BYTES))
    if not tool:
        raise Refused("invalid_call")
    nodes = 0

    def visit(value: Any, depth: int) -> None:
        nonlocal nodes, raw_bytes
        nodes += 1
        if depth > MAX_DEPTH or nodes > MAX_NODES:
            raise Refused("limit")
        kind = type(value)
        if kind is str:
            raw_bytes += len(_utf8(value, MAX_CALL_BYTES))
        elif kind is int:
            if not MIN_INTEGER <= value <= MAX_INTEGER:
                raise Refused("invalid_call")
        elif value is None or kind is bool:
            pass
        elif kind is list or kind is dict:
            if len(value) > MAX_NODES:
                raise Refused("limit")
            if kind is list:
                for item in value:
                    visit(item, depth + 1)
            else:
                for key, item in value.items():
                    raw_bytes += len(_utf8(key, MAX_CALL_BYTES))
                    if raw_bytes > MAX_CALL_BYTES:
                        raise Refused("limit")
                    visit(item, depth + 1)
        else:
            raise Refused("invalid_call")
        if raw_bytes > MAX_CALL_BYTES:
            raise Refused("limit")

    visit(args, 0)  # cycles also terminate at the finite depth bound
    # Preflight bounds allocation even when JSON escaping expands the strings.
    key = json.dumps([tool, args], ensure_ascii=False, sort_keys=True,
                     separators=(",", ":"), allow_nan=False).encode("utf-8")
    if len(key) > MAX_CALL_BYTES:
        raise Refused("limit")
    return key


def _parse_args(text: str) -> object:
    _utf8(text, MAX_CALL_BYTES)
    # Bound decoder nesting before calling into the stdlib parser. Ignore
    # delimiters inside strings; syntax validity is still decided by json.loads.
    nesting = 0
    in_string = False
    escaped = False
    for char in text:
        if in_string:
            if escaped:
                escaped = False
            elif char == "\\":
                escaped = True
            elif char == '"':
                in_string = False
        elif char == '"':
            in_string = True
        elif char in "[{":
            nesting += 1
            if nesting > MAX_DEPTH + 1:
                raise Refused("limit")
        elif char in "]}":
            nesting -= 1

    def integer(token: str) -> int:
        # Limit conversion before Python's arbitrary-precision integer allocation.
        if len(token.lstrip("-")) > 20:
            raise Refused("invalid_call")
        value = int(token)
        if not MIN_INTEGER <= value <= MAX_INTEGER:
            raise Refused("invalid_call")
        return value

    def number(_token: str) -> None:
        raise Refused("invalid_call")

    def pairs(items: list) -> dict:
        result = {}
        for key, value in items:
            if key in result:
                raise Refused("invalid_call")
            result[key] = value
        return result

    try:
        # Input bytes are capped; decoder recursion failures become refusals.
        return json.loads(text, parse_int=integer, parse_float=number,
                          parse_constant=number, object_pairs_hook=pairs)
    except (ValueError, RecursionError) as error:
        if isinstance(error, Refused):
            raise
        raise Refused("invalid_call") from None


class Think:
    """One finite work budget and non-evicting call history for an entire think.

    Tool charge = canonical tuple UTF-8 bytes + 1. Recall charge = item count + 1.
    Reply charge = UTF-8 bytes * MAX_REPEAT_BYTES * REPEAT_COUNT + 1 (scan bound).
    charge_thinking accounts caller-supplied work, including repair turns. All
    validation and capacity checks precede state changes. There is no refund,
    reset, restore, or mutable public budget/history API.
    """

    def __init__(self, work_budget: int):
        _uint(work_budget)
        self._budget = work_budget
        self._used = 0
        self._calls: set[bytes] = set()
        self._history_bytes = 0
        self._stopped = False

    @property
    def used(self) -> int:
        return self._used

    @property
    def remaining(self) -> int:
        return self._budget - self._used

    @property
    def call_count(self) -> int:
        return len(self._calls)

    @property
    def history_bytes(self) -> int:
        return self._history_bytes

    @property
    def stopped(self) -> bool:
        return self._stopped

    def _running(self) -> None:
        if self._stopped:
            raise Refused("stopped")

    def charge_thinking(self, units: int) -> None:
        self._running()
        _uint(units)
        if units > self.remaining:
            raise Refused("budget")
        self._used += units

    def admit_tool(self, tool: str, args: object) -> None:
        self._running()
        key = _canonical_key(tool, args)
        if key in self._calls:
            raise Refused("duplicate_tool")
        if len(self._calls) >= MAX_CALLS or self._history_bytes + len(key) > MAX_HISTORY_BYTES:
            raise Refused("limit")
        self.charge_thinking(len(key) + 1)
        self._calls.add(key)
        self._history_bytes += len(key)

    def admit_tool_json(self, tool: str, arguments_json: str) -> None:
        """Strict bounded JSON entry point; the tool name is an ordinary string."""
        self._running()
        self.admit_tool(tool, _parse_args(arguments_json))

    def recall(self, results: list | tuple) -> Recall:
        self._running()
        if type(results) not in (list, tuple):
            raise Refused("invalid_call")
        if len(results) > MAX_NODES:
            raise Refused("limit")
        answer = Recall(tuple(results))
        self.charge_thinking(len(results) + 1)
        return answer

    def check_reply(self, accumulated_reply: str) -> ReplyDecision:
        """Inspect the WHOLE accumulated reply, never just the latest chunk.

        Hold all chunks until the final check. Three contiguous identical UTF-8
        runs of 1..32 bytes anywhere stop the reply. Limits never truncate text.
        STOP consumes scan work and latches; subsequent operations are refused.
        """
        self._running()
        data = _utf8(accumulated_reply, MAX_REPLY_BYTES)
        self.charge_thinking(len(data) * MAX_REPEAT_BYTES * REPEAT_COUNT + 1)
        boundaries = {0}
        offset = 0
        for char in accumulated_reply:
            offset += len(char.encode("utf-8"))
            boundaries.add(offset)
        for start in sorted(boundaries):
            for width in range(1, min(MAX_REPEAT_BYTES, (len(data) - start) // 3) + 1):
                if start + width not in boundaries:
                    continue
                run = data[start:start + width]
                if all(data[start + n * width:start + (n + 1) * width] == run
                       for n in range(1, REPEAT_COUNT)):
                    self._stopped = True
                    return ReplyDecision.STOP
        return ReplyDecision.CONTINUE

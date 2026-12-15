"""Opt-in, deterministic planning prompts; no provider calls or authority.

Import this submodule directly. StablePrompt.build(PromptTail(...)) returns the
existing gateway input: exactly two string fields, ``system`` and ``user``.
Callers bound input sizes, choose a standing identity/instructions/ordered kit,
validate model replies, and retain all grant/effect checks. This helper promises
no cache hits or token savings and does not inspect clocks or ambient state.

Nested JSON objects sort by Unicode scalar value (equivalently valid UTF-8 byte
order); top-level fields use Rust's declaration order. Strings use JSON escaping
without ASCII escaping or Unicode normalization. The portable value subset is
None, exact bool/str/int (signed 64-bit), list/tuple arrays and string-keyed dict
objects. Floats, custom types, lone surrogates and cycles raise ValueError.
Inputs are read, never modified or retained in the returned strings. Containers
remain caller-owned: do not mutate them concurrently with a build.
"""

from dataclasses import dataclass
import json
from typing import Any

__all__ = ["StablePrompt", "PromptTail"]


def _string(value: object) -> str:
    if type(value) is not str:
        raise ValueError("planning prompt strings must be plain str")
    if any(0xD800 <= ord(char) <= 0xDFFF for char in value):
        raise ValueError("planning prompt strings must contain Unicode scalars")
    return value


def _snapshot(value: Any, active: set[int]) -> object:
    """Validate and copy the portable JSON subset without user callbacks."""
    kind = type(value)
    if value is None or kind is bool:
        return value
    if kind is str:
        return _string(value)
    if kind is int:
        if not -(1 << 63) <= value < (1 << 63):
            raise ValueError("planning prompt integers must fit signed 64-bit")
        return value
    if kind not in (dict, list, tuple):
        raise ValueError("unsupported planning prompt JSON value")
    marker = id(value)
    if marker in active:
        raise ValueError("cyclic planning prompt JSON value")
    active.add(marker)
    try:
        if kind is dict:
            for key in value:
                _string(key)
            return {key: _snapshot(value[key], active) for key in sorted(value)}
        return [_snapshot(item, active) for item in value]
    finally:
        active.remove(marker)


def _encode(fields: dict[str, object]) -> str:
    # Nested objects are already sorted; preserve the explicit outer field order.
    try:
        snapshot = {key: _snapshot(value, set()) for key, value in fields.items()}
        return json.dumps(snapshot, ensure_ascii=False, allow_nan=False,
                          separators=(",", ":"))
    except RecursionError as error:
        raise ValueError("planning prompt JSON nesting is too deep") from error


@dataclass(frozen=True)
class PromptTail:
    """Caller-owned volatile JSON context, serialized only into user."""

    observations: object
    events: object
    goals: object
    program: object


@dataclass(frozen=True)
class StablePrompt:
    """Standing context; kit order is significant, not sorted or deduplicated."""

    identity: str
    instructions: str
    kit: list[str] | tuple[str, ...]
    reply_schema: object

    def build(self, tail: PromptTail) -> dict[str, str]:
        """Return fresh system/user strings, or ValueError without input edits."""
        if type(tail) is not PromptTail:
            raise ValueError("tail must be a PromptTail")
        _string(self.identity)
        _string(self.instructions)
        if type(self.kit) not in (list, tuple):
            raise ValueError("kit must be an ordered plain list or tuple")
        for verb in self.kit:
            _string(verb)
        system = _encode({"identity": self.identity,
                          "instructions": self.instructions,
                          "kit": self.kit, "reply_schema": self.reply_schema})
        user = _encode({"observations": tail.observations, "events": tail.events,
                        "goals": tail.goals, "program": tail.program})
        return {"system": system, "user": user}

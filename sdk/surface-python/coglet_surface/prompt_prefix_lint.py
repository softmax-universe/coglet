"""Opt-in, caller-owned accepted-request prefix diagnostic; no request I/O.

Import this submodule directly. Keep one state per caller-selected stream and
observe the exact system string supplied to a request, only after the caller
knows whether it was accepted. This helper does not infer acceptance, mutate
requests, emit logs, or claim provider cache hits. Only SHA-256 digests survive
an observation; system text is neither retained nor returned.
"""

from dataclasses import dataclass
import hashlib

__all__ = ["PromptPrefixState", "PromptPrefixWarning", "observe_prompt_prefix"]


def _digest(value: str) -> None:
    if type(value) is not str:
        raise TypeError("digest must be a string")
    if len(value) != 64 or any(char not in "0123456789abcdef" for char in value):
        raise ValueError("digest must be lowercase SHA-256 hex")


@dataclass(frozen=True)
class PromptPrefixState:
    """Last accepted system digest; None or empty means no baseline.

    Immutable values may be copied to fork a stream; observations return the
    next state without changing the input. A digest of an empty system string
    is a real baseline, distinct from the absent/empty digest sentinel.
    """

    system_sha256: str | None = None

    def __post_init__(self) -> None:
        if self.system_sha256 is not None and self.system_sha256 != "":
            _digest(self.system_sha256)

    @property
    def has_baseline(self) -> bool:
        return bool(self.system_sha256)


@dataclass(frozen=True)
class PromptPrefixWarning:
    """A changed accepted prefix, represented only by previous/current hex."""

    previous_sha256: str
    system_sha256: str

    def __post_init__(self) -> None:
        _digest(self.previous_sha256)
        _digest(self.system_sha256)


def observe_prompt_prefix(
    state: PromptPrefixState, system: str | None, accepted: bool,
) -> tuple[PromptPrefixState, PromptPrefixWarning | None]:
    """Compare exact UTF-8 bytes, without normalization or JSON reserialization.

    Rejected requests and missing systems return the original state. The first
    accepted string seeds silently; each later change warns and advances once,
    including a return to a formerly seen prefix. Invalid accepted system text
    (including lone surrogates) raises without changing the supplied state.
    """
    if type(state) is not PromptPrefixState:
        raise TypeError("state must be a PromptPrefixState")
    if type(accepted) is not bool:
        raise TypeError("accepted must be a bool")
    if not accepted or system is None:
        return state, None
    if type(system) is not str:
        raise TypeError("system must be a string or None")
    current = hashlib.sha256(system.encode("utf-8")).hexdigest()
    if current == state.system_sha256:
        return state, None
    previous = state.system_sha256
    warning = PromptPrefixWarning(previous, current) if previous else None
    return PromptPrefixState(current), warning

"""Caller-owned, bounded two-timescale working attention (no I/O or scheduling).

Import from this public submodule. All times are supplied logical microseconds;
all token charges are supplied exact accounting units, including separators. They
are not tokenizer estimates or provider-token claims. Text is concatenated as-is.
Recent raw events slide out on TTL/capacity; keep a separate caller-owned journal
if those events must be durable. Episodic notes NEVER slide out without an exact
successful persistence acknowledgment. This is not a memory adapter or router.

Every refused operation raises AttentionRefused without changing any state,
including time. Immutable snapshots/outputs may safely outlive later transitions.
Instances are caller-serialized, not thread-safe. See examples/attention_context.py.
"""
from dataclasses import asdict, dataclass, replace
import json

__all__ = ["Attention", "AttentionRefused", "Fragment", "Limits", "Note",
           "Prompt", "Recent", "Rollover", "Snapshot", "Summary"]

_U64 = (1 << 64) - 1


class AttentionRefused(ValueError):
    """Invalid, stale, unavailable or over-budget input; state is unchanged."""


def _integer(value: int, name: str, low: int = 0, high: int = _U64) -> None:
    if type(value) is not int or not low <= value <= high:
        raise AttentionRefused(f"{name} must be an integer in [{low}, {high}]")


def _size(text: str) -> int:
    if type(text) is not str:
        raise AttentionRefused("text must be a UTF-8 string")
    try:
        return len(text.encode("utf-8"))
    except UnicodeEncodeError as exc:
        raise AttentionRefused("text must be valid UTF-8") from exc


@dataclass(frozen=True)
class Fragment:
    """Nonempty UTF-8 text (<=8192 bytes) and supplied charge (1..8192)."""
    text: str
    tokens: int

    def __post_init__(self) -> None:
        if not 1 <= _size(self.text) <= 8192:
            raise AttentionRefused("fragment must contain 1..8192 UTF-8 bytes")
        _integer(self.tokens, "tokens", 1, 8192)


@dataclass(frozen=True)
class Limits:
    """Finite per-tier caps; TTL is inclusive at the exact boundary.

    The maximum prompt is 16384 + notes_max*note_bytes + recent_bytes
    UTF-8 bytes, with the analogous bound for supplied token charges. At most
    one additional bounded note is held outside the prompt during rollover.
    """
    recent_us: int = 24_000_000
    recent_bytes: int = 512
    recent_tokens: int = 512
    recent_max: int = 24
    notes_max: int = 3
    note_bytes: int = 64
    note_tokens: int = 64

    def __post_init__(self) -> None:
        for name, high in (("recent_us", 3_600_000_000),
                           ("recent_bytes", 32768), ("recent_tokens", 32768),
                           ("recent_max", 256), ("notes_max", 32),
                           ("note_bytes", 2048), ("note_tokens", 2048)):
            _integer(getattr(self, name), name, 1, high)


@dataclass(frozen=True)
class Recent:
    seq: int
    at: int
    completed: bool
    fragment: Fragment


@dataclass(frozen=True)
class Note:
    generation: int
    first: int
    through: int
    fragment: Fragment


@dataclass(frozen=True)
class Summary:
    """Frozen completed prefix; later events are not part of this generation."""
    generation: int
    first: int
    through: int
    prompt: str
    tokens: int


@dataclass(frozen=True)
class Prompt:
    text: str
    tokens: int


@dataclass(frozen=True)
class Rollover:
    """Persist oldest, then acknowledge BOTH generations after durable success.

    Pending is deliberately absent from prompts until acknowledgment. A timeout,
    failed write or merely staging a write must not be acknowledged as success.
    """
    oldest: Note
    replacement: Note


@dataclass(frozen=True)
class Snapshot:
    """Read-only transition state; not a wire format or persistence authority."""
    limits: Limits
    system: Fragment
    presence: Fragment
    now: int = 0
    next_seq: int = 1
    generation: int = 0
    recent: tuple[Recent, ...] = ()
    notes: tuple[Note, ...] = ()
    flight: Summary | None = None
    pending: Note | None = None


def _fragment(fragment: Fragment) -> None:
    if type(fragment) is not Fragment:
        raise AttentionRefused("expected Fragment")
    fragment.__post_init__()


def _install(state: Snapshot, note: Note) -> Snapshot:
    return replace(state, notes=state.notes + (note,),
                   recent=tuple(e for e in state.recent
                                if not note.first <= e.seq <= note.through))


class Attention:
    """Small synchronous state machine; caller decides when/how to generate notes.

    event/begin/complete/acknowledge/prompt take monotonic supplied time. Only
    successful calls advance time and expire recent events. No callback, model,
    tokenizer, filesystem or provider is invoked. Access snapshot/rollover without
    advancing time. Replaying recorded method inputs yields identical outputs and
    state_bytes; state_bytes is diagnostic canonical JSON, not an import protocol.
    """

    def __init__(self, limits: Limits, system: Fragment, presence: Fragment):
        if type(limits) is not Limits:
            raise AttentionRefused("expected Limits")
        limits.__post_init__()
        _fragment(system)
        _fragment(presence)
        self._state = Snapshot(limits, system, presence)

    @property
    def snapshot(self) -> Snapshot:
        return self._state

    @property
    def rollover(self) -> Rollover | None:
        s = self._state
        return Rollover(s.notes[0], s.pending) if s.pending is not None else None

    def state_bytes(self) -> bytes:
        return json.dumps(asdict(self._state), ensure_ascii=False, sort_keys=True,
                          separators=(",", ":")).encode("utf-8")

    def _advance(self, now: int) -> Snapshot:
        _integer(now, "now")
        s = self._state
        if now < s.now:
            raise AttentionRefused("logical time cannot go backwards")
        before = max(0, now - s.limits.recent_us)
        return replace(s, now=now, recent=tuple(e for e in s.recent if e.at >= before))

    def event(self, now: int, fragment: Fragment, *, completed: bool = True) -> int:
        """Append an event, sliding oldest raw events to fit byte/token/count caps."""
        _fragment(fragment)
        if type(completed) is not bool:
            raise AttentionRefused("completed must be bool")
        s = self._advance(now)
        limits = s.limits
        size = _size(fragment.text)
        if size > limits.recent_bytes or fragment.tokens > limits.recent_tokens:
            raise AttentionRefused("event exceeds recent budget")
        if s.next_seq == _U64:
            raise AttentionRefused("sequence exhausted")
        recent = list(s.recent)
        total_bytes = sum(_size(e.fragment.text) for e in recent) + size
        total_tokens = sum(e.fragment.tokens for e in recent) + fragment.tokens
        while (len(recent) >= limits.recent_max or total_bytes > limits.recent_bytes
               or total_tokens > limits.recent_tokens):
            removed = recent.pop(0).fragment
            total_bytes -= _size(removed.text)
            total_tokens -= removed.tokens
        recent.append(Recent(s.next_seq, now, completed, fragment))
        self._state = replace(s, next_seq=s.next_seq + 1, recent=tuple(recent))
        return s.next_seq

    def begin(self, now: int) -> Summary:
        """Snapshot only the contiguous completed prefix, never an incomplete tail."""
        s = self._advance(now)
        if s.flight is not None or s.pending is not None:
            raise AttentionRefused("note generation or rollover already pending")
        prefix = []
        for event in s.recent:
            if not event.completed:
                break
            prefix.append(event)
        if not prefix or s.generation == _U64:
            raise AttentionRefused("no completed prefix or generation exhausted")
        summary = Summary(s.generation + 1, prefix[0].seq, prefix[-1].seq,
                          "".join(e.fragment.text for e in prefix),
                          sum(e.fragment.tokens for e in prefix))
        self._state = replace(s, generation=summary.generation, flight=summary)
        return summary

    def complete(self, now: int, generation: int, fragment: Fragment) -> Note:
        """Install a matching note or stage ONE replacement until persistence ack."""
        _integer(generation, "generation", 1)
        _fragment(fragment)
        s = self._advance(now)
        if s.flight is None or generation != s.flight.generation:
            raise AttentionRefused("stale or duplicate generation")
        if (_size(fragment.text) > s.limits.note_bytes
                or fragment.tokens > s.limits.note_tokens):
            raise AttentionRefused("note exceeds budget")
        note = Note(generation, s.flight.first, s.flight.through, fragment)
        s = replace(s, flight=None)
        if len(s.notes) == s.limits.notes_max:
            s = replace(s, pending=note)
        else:
            s = _install(s, note)
        self._state = s
        return note

    def acknowledge(self, now: int, oldest_generation: int,
                    replacement_generation: int, *, persisted: bool) -> Note:
        """Release oldest ONLY on explicit successful exact-pair persistence ack.

        Caller owns verifying durable success; this method does not perform or
        authenticate a write. Failure leaves the same rollover available to retry.
        Both generations prevent stale/duplicate acknowledgments from releasing
        a later rollover. Events newer than the replacement snapshot survive.
        """
        _integer(oldest_generation, "oldest_generation", 1)
        _integer(replacement_generation, "replacement_generation", 1)
        if type(persisted) is not bool or not persisted:
            raise AttentionRefused("successful persistence acknowledgment required")
        s = self._advance(now)
        if (s.pending is None or not s.notes
                or s.notes[0].generation != oldest_generation
                or s.pending.generation != replacement_generation):
            raise AttentionRefused("stale or duplicate acknowledgment")
        note = s.pending
        self._state = _install(replace(s, notes=s.notes[1:], pending=None), note)
        return note

    def prompt(self, now: int) -> Prompt:
        """system + presence + installed notes + recent; no implicit separators."""
        s = self._advance(now)
        fragments = (s.system, s.presence) + tuple(n.fragment for n in s.notes) + tuple(
            e.fragment for e in s.recent)
        prompt = Prompt("".join(f.text for f in fragments), sum(f.tokens for f in fragments))
        self._state = s
        return prompt

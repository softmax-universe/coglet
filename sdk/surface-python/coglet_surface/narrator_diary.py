"""Opt-in recorded completed-run diary; no I/O, narration or prompt injection.

Import this module directly. All operations are pure: keep the returned Diary
explicitly. Metadata is advisory; the caller's transcript remains authoritative.
"""

from dataclasses import dataclass, field
import unicodedata

MAX_ENTRIES = 8192
MAX_BYTES = 16 * 1024 * 1024
MAX_ENTRY_BYTES = 1024 * 1024
MAX_ID_BYTES = 128
U64_MAX = (1 << 64) - 1
TRANSCRIPT_PRECEDENCE = "Where diary and transcript disagree, transcript is authoritative."


def _uint(value: int, name: str, maximum: int, minimum: int = 0) -> None:
    if type(value) is not int:
        raise TypeError(f"{name} must be an integer")
    if not minimum <= value <= maximum:
        raise ValueError(f"{name} outside {minimum}..{maximum}")


def _text(value: str, name: str, maximum: int, minimum: int = 0) -> int:
    if type(value) is not str:
        raise TypeError(f"{name} must be a string")
    # Bound work before allocating the UTF-8 representation.
    if not minimum <= len(value) <= maximum:
        raise ValueError(f"{name} exceeds byte bound or is empty")
    try:
        size = len(value.encode("utf-8"))
    except UnicodeEncodeError as exc:
        raise ValueError(f"{name} must be valid UTF-8") from exc
    if not minimum <= size <= maximum:
        raise ValueError(f"{name} exceeds byte bound or is empty")
    return size


@dataclass(frozen=True)
class Entry:
    """One whole completed run, recorded by the caller, never by a model here.

    Sequence starts at zero and advances by one; timestamps are not used to
    order runs. IDs have exact identity (no Unicode normalization).
    """

    run_id: str
    sequence: int
    text: str

    def __post_init__(self) -> None:
        _text(self.run_id, "run_id", MAX_ID_BYTES, 1)
        if any(unicodedata.category(c) == "Cc" for c in self.run_id):
            raise ValueError("run_id contains controls")
        _uint(self.sequence, "sequence", U64_MAX)
        _text(self.text, "text", MAX_ENTRY_BYTES)

    @property
    def byte_size(self) -> int:
        """Payload bytes: UTF-8 ID plus text; no truncation or hidden framing."""
        return len(self.run_id.encode("utf-8")) + len(self.text.encode("utf-8"))


@dataclass(frozen=True)
class FrozenRange:
    """Self-contained replay input, not a cursor into a live Diary.

    Half-open [start, stop) selects whole runs. Empty ranges are explicit.
    Retaining this value is the caller's responsibility; no ambient store exists.
    """

    start: int
    stop: int
    entries: tuple[Entry, ...]

    def __post_init__(self) -> None:
        _uint(self.start, "start", U64_MAX)
        _uint(self.stop, "stop", U64_MAX)
        if self.stop < self.start:
            raise ValueError("reversed range")
        if type(self.entries) is not tuple:
            raise TypeError("entries must be a tuple")
        if len(self.entries) > MAX_ENTRIES or self.stop - self.start != len(self.entries):
            raise ValueError("range length mismatch")
        seen = set()
        size = 0
        for offset, entry in enumerate(self.entries):
            if type(entry) is not Entry:
                raise TypeError("entries must contain Entry values")
            if entry.sequence != self.start + offset or entry.run_id in seen:
                raise ValueError("gapped sequence or duplicate run_id")
            seen.add(entry.run_id)
            size += entry.byte_size
            if size > MAX_BYTES:
                raise ValueError("range byte limit exceeded")

    @property
    def byte_size(self) -> int:
        return sum(entry.byte_size for entry in self.entries)


@dataclass(frozen=True)
class Context:
    """Separate advisory diary and authoritative transcript, not a prompt.

    This record is never automatically injected, concatenated or sent anywhere.
    The precedence field is descriptive, not an enforcement of model behavior.
    """

    diary: FrozenRange
    transcript: tuple[str, ...]
    precedence: str = field(default=TRANSCRIPT_PRECEDENCE, init=False)


def select_context(
    frozen: FrozenRange, transcript: tuple[str, ...], *, max_bytes: int
) -> Context:
    """Validate a finite combined payload bound and return distinct channels.

    The transcript is caller-supplied, already-authorized text, at most 8192
    chunks. ID/text bytes plus transcript UTF-8 bytes count toward max_bytes.
    This does not reconcile claims or rewrite authoritative transcript text.
    """
    _uint(max_bytes, "max_bytes", MAX_BYTES)
    if type(frozen) is not FrozenRange:
        raise TypeError("frozen must be a FrozenRange")
    if type(transcript) is not tuple:
        raise TypeError("transcript must be a tuple")
    if len(transcript) > MAX_ENTRIES:
        raise ValueError("too many transcript chunks")
    size = frozen.byte_size
    if size > max_bytes:
        raise ValueError("context byte limit exceeded")
    for chunk in transcript:
        size += _text(chunk, "transcript chunk", max_bytes - size)
    return Context(frozen, transcript)


@dataclass(frozen=True)
class Diary:
    """Bounded immutable oldest-first completed-run log.

    append returns a new diary, evicting the oldest whole entries until both
    retention limits fit. An entry larger than either per-entry or diary byte
    limit is refused, never truncated. All accepted IDs remain reserved even
    after eviction, up to max_recorded_runs; exhaustion refuses new appends.
    Start a new explicit diary to reset provenance, never silently reset it.
    """

    max_entries: int
    max_bytes: int
    max_recorded_runs: int = MAX_ENTRIES
    _entries: tuple[Entry, ...] = field(default=(), init=False, repr=False)
    _seen: frozenset[str] = field(default=frozenset(), init=False, repr=False)
    _next: int = field(default=0, init=False, repr=False)

    def __post_init__(self) -> None:
        _uint(self.max_entries, "max_entries", MAX_ENTRIES, 1)
        _uint(self.max_bytes, "max_bytes", MAX_BYTES, 1)
        _uint(self.max_recorded_runs, "max_recorded_runs", MAX_ENTRIES, 1)

    @property
    def entries(self) -> tuple[Entry, ...]:
        return self._entries

    @property
    def next_sequence(self) -> int:
        return self._next

    @property
    def first_sequence(self) -> int:
        return self._entries[0].sequence if self._entries else self._next

    def append(self, entry: Entry) -> "Diary":
        """Accept exactly the next sequence and a never-accepted run ID.

        Validation/refusal never mutates this diary or any caller input. Sequence
        gaps, ties, descending order, duplicate IDs (including evicted IDs), and
        exhausted provenance are errors; arrival order is never silently sorted.
        """
        if type(entry) is not Entry:
            raise TypeError("entry must be an Entry")
        if entry.sequence != self._next:
            raise ValueError("sequence must equal next_sequence")
        if entry.run_id in self._seen:
            raise ValueError("duplicate run_id")
        if self._next == U64_MAX or len(self._seen) == self.max_recorded_runs:
            raise ValueError("provenance capacity exhausted")
        if entry.byte_size > self.max_bytes:
            raise ValueError("entry exceeds diary byte limit")
        entries = self._entries + (entry,)
        size = sum(item.byte_size for item in entries)
        cut = 0
        while len(entries) - cut > self.max_entries or size > self.max_bytes:
            size -= entries[cut].byte_size
            cut += 1
        result = Diary(self.max_entries, self.max_bytes, self.max_recorded_runs)
        object.__setattr__(result, "_entries", entries[cut:])
        object.__setattr__(result, "_seen", self._seen | {entry.run_id})
        object.__setattr__(result, "_next", self._next + 1)
        return result

    def freeze(self, start: int, stop: int, *, max_bytes: int) -> FrozenRange:
        """Select retained whole runs [start, stop), with an explicit output cap.

        Both cursors must be in [first_sequence, next_sequence]. Evicted or
        future cursors fail, including empty ranges outside this interval.
        Snapshots survive later appends/eviction; replay uses the snapshot, not
        a fresh selection against the later diary.
        """
        _uint(max_bytes, "max_bytes", MAX_BYTES)
        _uint(start, "start", U64_MAX)
        _uint(stop, "stop", U64_MAX)
        if not self.first_sequence <= start <= stop <= self._next:
            raise ValueError("range is reversed, evicted or beyond next_sequence")
        first = self.first_sequence
        selected = self._entries[start - first:stop - first]
        if sum(item.byte_size for item in selected) > max_bytes:
            raise ValueError("range exceeds output byte limit")
        return FrozenRange(start, stop, selected)

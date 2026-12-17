"""Opt-in caller-owned staged prefix compaction; import this module directly.

All operations are pure values. Time, expiry and occupancy are supplied by the
caller; none is evidence of cache reuse or authority to disclose prompt text.
There is no summarizer, persistence, provider, wall clock or live integration.
"""
from dataclasses import dataclass, replace
from enum import Enum

MAX_PREFIX_BYTES = 192 * 1024
MAX_SUMMARY_BYTES = 16 * 1024
MAX_SUMMARY_CHARS = 6000
_MAX_U64 = 2**64 - 1


def _uint(value, name, maximum=_MAX_U64):
    if type(value) is not int or not 0 <= value <= maximum:
        raise ValueError(f'invalid {name}')


def _utf8(text, limit, name):
    if type(text) is not str or len(text) > limit:
        raise ValueError(f'invalid {name}')
    try:
        raw = text.encode('utf-8')
    except UnicodeError as exc:
        raise ValueError(f'invalid {name} UTF-8') from exc
    if len(raw) > limit:
        raise ValueError(f'{name} byte limit')
    return raw


def _cut(prefix, cut_bytes):
    raw = _utf8(prefix, MAX_PREFIX_BYTES, 'prefix')
    _uint(cut_bytes, 'cut', len(raw))
    if cut_bytes == 0:
        raise ValueError('empty cut')
    try:
        raw[:cut_bytes].decode('utf-8')
    except UnicodeError as exc:
        raise ValueError('cut splits UTF-8') from exc
    return raw


def _fields(value, names):
    if type(value) is not dict or value.keys() != set(names):
        raise ValueError('invalid snapshot fields')
    return value


@dataclass(frozen=True)
class Occupancy:
    """Counts in one caller-selected unit; no token estimation is performed."""
    used: int
    capacity: int

    def __post_init__(self):
        _uint(self.used, 'used')
        _uint(self.capacity, 'capacity')
        if self.capacity == 0 or self.used > self.capacity:
            raise ValueError('invalid occupancy')


@dataclass(frozen=True)
class PrefixBinding:
    generation: int
    prefix: str
    cut_bytes: int

    def __post_init__(self):
        _uint(self.generation, 'generation')
        _cut(self.prefix, self.cut_bytes)

    @property
    def input(self):
        """Exact text before the byte cut, with no Unicode normalization."""
        return self.prefix.encode('utf-8')[:self.cut_bytes].decode('utf-8')

    def snapshot(self):
        return dict(generation=self.generation, prefix=self.prefix, cut_bytes=self.cut_bytes)

    @classmethod
    def restore(cls, value):
        return cls(**_fields(value, ('generation', 'prefix', 'cut_bytes')))


@dataclass(frozen=True)
class ProducedSummary:
    """Text produced elsewhere for exactly one generation/prefix/cut binding."""
    binding: PrefixBinding
    text: str

    def __post_init__(self):
        if type(self.binding) is not PrefixBinding:
            raise ValueError('invalid binding')
        _utf8(self.text, MAX_SUMMARY_BYTES, 'summary')
        if not self.text.strip() or len(self.text) > MAX_SUMMARY_CHARS:
            raise ValueError('empty or oversized summary')

    def snapshot(self):
        return dict(binding=self.binding.snapshot(), text=self.text)

    @classmethod
    def restore(cls, value):
        value = _fields(value, ('binding', 'text'))
        return cls(PrefixBinding.restore(value['binding']), value['text'])


class PrefixDecision(str, Enum):
    PRESERVED = 'preserved'
    NEEDS_SUMMARY = 'needs_summary'
    ACTIVATED = 'activated'


@dataclass(frozen=True)
class Observation:
    controller: 'PrefixController'
    decision: PrefixDecision

    @property
    def prefix(self):
        """Caller may assemble this prefix with its current volatile tail."""
        return self.controller.prefix


@dataclass(frozen=True)
class PrefixController:
    """Immutable state; keep the returned controller after every operation.

    Use create() for a new source and restore() for a trusted restart snapshot.
    Rejections raise ValueError without changing the original value. A single
    staged job is allowed. Start a new controller explicitly for a changed source.
    """
    source_prefix: str
    source_cut_bytes: int
    prefix: str
    cut_bytes: int
    generation: int
    last_ms: int
    expires_ms: int
    hard_ceiling_bps: int
    staged: ProducedSummary | None = None

    def __post_init__(self):
        source = _cut(self.source_prefix, self.source_cut_bytes)
        current = _cut(self.prefix, self.cut_bytes)
        _uint(self.generation, 'generation')
        _uint(self.last_ms, 'logical time')
        _uint(self.expires_ms, 'expiry')
        _uint(self.hard_ceiling_bps, 'hard ceiling', 10000)
        if self.hard_ceiling_bps == 0:
            raise ValueError('invalid hard ceiling')
        if current[self.cut_bytes:] != source[self.source_cut_bytes:]:
            raise ValueError('changed source suffix')
        if self.generation == 0 and (
            current != source or self.cut_bytes != self.source_cut_bytes
        ):
            raise ValueError('invalid initial generation')
        if self.generation > 0:
            # Every activated cut was a bounded, nonempty produced summary.
            text = current[:self.cut_bytes].decode('utf-8')
            ProducedSummary(self.binding, text)
        if self.staged is not None:
            self._validate_summary(self.staged)

    @classmethod
    def create(cls, prefix, cut_bytes, now_ms, trusted_expires_ms, hard_ceiling_bps=9000):
        return cls(prefix, cut_bytes, prefix, cut_bytes, 0, now_ms,
                   trusted_expires_ms, hard_ceiling_bps)

    @property
    def binding(self):
        return PrefixBinding(self.generation, self.prefix, self.cut_bytes)

    def _clock(self, now_ms):
        _uint(now_ms, 'logical time')
        if now_ms < self.last_ms:
            raise ValueError('clock regressed')

    def _validate_summary(self, summary):
        if type(summary) is not ProducedSummary or summary.binding != self.binding:
            raise ValueError('wrong summary binding')
        suffix = self.prefix.encode('utf-8')[self.cut_bytes:]
        if len(summary.text.encode('utf-8')) + len(suffix) > MAX_PREFIX_BYTES:
            raise ValueError('compacted prefix byte limit')
        if self.generation == _MAX_U64:
            raise ValueError('generation exhausted')

    def stage(self, now_ms, summary):
        """Stage only, even if already expired; never overwrite a staged job."""
        self._clock(now_ms)
        self._validate_summary(summary)
        if self.staged is not None:
            raise ValueError('already staged')
        return replace(self, last_ms=now_ms, staged=summary)

    def set_expiry(self, now_ms, trusted_expires_ms):
        """Update a caller observation, not a keepalive; retain prefix and job."""
        self._clock(now_ms)
        _uint(trusted_expires_ms, 'expiry')
        return replace(self, last_ms=now_ms, expires_ms=trusted_expires_ms)

    def observe(self, now_ms, occupancy):
        """Activate at inclusive expiry OR inclusive occupancy ceiling.

        Missing work returns NEEDS_SUMMARY without inventing a summary or claiming
        that the prompt is safe to submit. Integer cross-products avoid rounding.
        """
        self._clock(now_ms)
        if type(occupancy) is not Occupancy:
            raise ValueError('invalid occupancy')
        eligible = (now_ms >= self.expires_ms or
                    occupancy.used * 10000 >= occupancy.capacity * self.hard_ceiling_bps)
        if not eligible:
            decision = PrefixDecision.PRESERVED
            state = replace(self, last_ms=now_ms)
        elif self.staged is None:
            decision = PrefixDecision.NEEDS_SUMMARY
            state = replace(self, last_ms=now_ms)
        else:
            raw = self.staged.text.encode('utf-8') + self.prefix.encode('utf-8')[self.cut_bytes:]
            state = replace(self, prefix=raw.decode('utf-8'),
                            cut_bytes=len(self.staged.text.encode('utf-8')),
                            generation=self.generation + 1, staged=None, last_ms=now_ms)
            decision = PrefixDecision.ACTIVATED
        return Observation(state, decision)

    def snapshot(self):
        """Fresh JSON-compatible value. Caller owns storage and its integrity."""
        return dict(version=1, source_prefix=self.source_prefix,
                    source_cut_bytes=self.source_cut_bytes, prefix=self.prefix,
                    cut_bytes=self.cut_bytes, generation=self.generation,
                    last_ms=self.last_ms, expires_ms=self.expires_ms,
                    hard_ceiling_bps=self.hard_ceiling_bps,
                    staged=None if self.staged is None else self.staged.snapshot())

    @classmethod
    def restore(cls, snapshot):
        """Strict schema, bounds and binding validation, never partial restoration.

        This detects invalid state, not malicious edits yielding another valid
        state. A snapshot is not authenticated and confers no caller authority.
        """
        value = dict(_fields(snapshot, (
            'version', 'source_prefix', 'source_cut_bytes', 'prefix', 'cut_bytes',
            'generation', 'last_ms', 'expires_ms', 'hard_ceiling_bps', 'staged')))
        if type(value.pop('version')) is not int or snapshot['version'] != 1:
            raise ValueError('unsupported snapshot version')
        if value['staged'] is not None:
            value['staged'] = ProducedSummary.restore(value['staged'])
        return cls(**value)

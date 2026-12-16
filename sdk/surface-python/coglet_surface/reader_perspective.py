"""Caller-owned reader-perspective rendering; not recall, storage or authority.

Pure local text rendering of explicit ``{id}`` references: no I/O, clock, global
state, ranking, membership or permission checks. Import from
``coglet_surface.reader_perspective``; see the package README for usage. This is
a behavioral port of ``ReaderPerspective.swift`` in the Swift surface SDK.

IDs are nonempty, at most 128 UTF-8 bytes, and matched on exact UTF-8 bytes
(no normalization or case folding). Names may be empty and are at most 256
bytes. At most 256 bindings, 16384 input bytes and 65536 output bytes are
accepted, inclusively. Every excess, malformed argument or lone surrogate
raises :class:`ReaderPerspectiveError`; no partial output is ever returned.

A reference ends at the next ``}`` and is valid only if nonempty and containing
neither ``{`` nor ``"``. Malformed openers are copied and scanning resumes at
the next byte (so an inner valid opener can still render). Unescaped double
quotes protect everything through their closing quote, or the end of input. A
quote is escaped exactly when preceded by an odd backslash run. Valid unquoted
reference IDs also obey the ID bound; quoted or malformed text is literal.
Replacement names are opaque: never reparsed or markup-escaped. The reader's own
ID renders as ``You`` only at the start of the rendered output or after
``. ``, ``! `` or ``? ``; otherwise ``you``.
"""
from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass

MAX_ID_BYTES = 128
MAX_NAME_BYTES = 256
MAX_BINDINGS = 256
MAX_INPUT_BYTES = 16384
MAX_OUTPUT_BYTES = 65536

_QUOTE, _BACKSLASH, _OPEN, _CLOSE = 34, 92, 123, 125
_BOUNDARY_PUNCTUATION = frozenset(b'.!?')


class ReaderPerspectiveError(ValueError):
    """A refusal; ``reason`` is one of the stable codes below."""

    REASONS = (
        'invalid_reader', 'invalid_text', 'invalid_binding', 'invalid_id',
        'name_too_large', 'too_many_bindings', 'duplicate_id',
        'input_too_large', 'output_too_large',
    )

    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


@dataclass(frozen=True, slots=True)
class ReaderPerspectiveName:
    """One caller-supplied reader-local name, kept as an explicit pair so
    duplicate and canonically equivalent but byte-distinct IDs are visible."""

    id: str
    display_name: str


def _encode(value: object, reason: str) -> bytes:
    if type(value) is not str:
        raise ReaderPerspectiveError(reason)
    try:
        return value.encode('utf-8')
    except UnicodeEncodeError:  # lone surrogate: not a UTF-8 scalar sequence
        raise ReaderPerspectiveError(reason) from None


def _bindings(names: object) -> dict[bytes, bytes]:
    if names is None:
        return {}
    if not isinstance(names, (list, tuple)):
        raise ReaderPerspectiveError('invalid_binding')
    if len(names) > MAX_BINDINGS:
        raise ReaderPerspectiveError('too_many_bindings')
    lookup: dict[bytes, bytes] = {}
    for binding in names:
        if type(binding) is ReaderPerspectiveName:
            raw_id, raw_name = binding.id, binding.display_name
        elif type(binding) is tuple and len(binding) == 2:
            raw_id, raw_name = binding
        else:
            raise ReaderPerspectiveError('invalid_binding')
        key = _encode(raw_id, 'invalid_id')
        if not key or len(key) > MAX_ID_BYTES:
            raise ReaderPerspectiveError('invalid_id')
        name = _encode(raw_name, 'invalid_binding')
        if len(name) > MAX_NAME_BYTES:
            raise ReaderPerspectiveError('name_too_large')
        if key in lookup:
            raise ReaderPerspectiveError('duplicate_id')
        lookup[key] = name
    return lookup


def render(
    text: str, reader: str,
    names: Sequence[ReaderPerspectiveName | tuple[str, str]] | None = None,
) -> str:
    """Render ``text`` from ``reader``'s point of view.

    ``names`` is a list or tuple of ``ReaderPerspectiveName`` or ``(id, name)``
    pairs, never a mapping, so duplicates are detected rather than overwritten.
    Unknown IDs render as themselves. Raises :class:`ReaderPerspectiveError`.
    """
    self_id = _encode(reader, 'invalid_reader')
    if not self_id or len(self_id) > MAX_ID_BYTES:
        raise ReaderPerspectiveError('invalid_reader')
    if type(text) is not str:
        raise ReaderPerspectiveError('invalid_text')
    if len(text) > MAX_INPUT_BYTES:  # a code point is at least one byte
        raise ReaderPerspectiveError('input_too_large')
    data = _encode(text, 'invalid_text')
    if len(data) > MAX_INPUT_BYTES:
        raise ReaderPerspectiveError('input_too_large')
    lookup = _bindings(names)

    size = len(data)
    out = bytearray()
    position = 0
    quoted = False
    odd_slashes = False
    # Next-delimiter caches keep opener scanning linear: each is an index of the
    # next such byte at or after the last search start, or ``size`` if none.
    next_close = next_open = next_quote = -1
    while position < size:
        byte = data[position]
        if byte == _QUOTE and not odd_slashes:
            quoted = not quoted
        odd_slashes = (not odd_slashes) if byte == _BACKSLASH else False
        if byte == _OPEN and not quoted:
            if next_close <= position:
                found = data.find(b'}', position + 1)
                next_close = size if found < 0 else found
            end = next_close
            if next_open <= position:
                found = data.find(b'{', position + 1)
                next_open = size if found < 0 else found
            if next_quote <= position:
                found = data.find(b'"', position + 1)
                next_quote = size if found < 0 else found
            if end < size and end > position + 1 and next_open > end and next_quote > end:
                if end - position - 1 > MAX_ID_BYTES:
                    raise ReaderPerspectiveError('invalid_id')
                ref = bytes(data[position + 1:end])
                if ref == self_id:
                    boundary = not out or (
                        len(out) >= 2 and out[-1] == 32 and out[-2] in _BOUNDARY_PUNCTUATION)
                    replacement = b'You' if boundary else b'you'
                else:
                    replacement = lookup.get(ref, ref)
                if len(replacement) > MAX_OUTPUT_BYTES - len(out):
                    raise ReaderPerspectiveError('output_too_large')
                out += replacement
                position = end + 1
                odd_slashes = False
                continue
        if len(out) >= MAX_OUTPUT_BYTES:
            raise ReaderPerspectiveError('output_too_large')
        out.append(byte)
        position += 1
    return out.decode('utf-8')

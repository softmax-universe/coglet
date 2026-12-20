"""Standalone L8 speech-act envelopes; not a new frozen router message or grant.

The closed record is ``{performative, correlation_id, sender, recipient, payload}``.
Identities are coglet IDs and correlation IDs follow ``spec/conventions.md``.
Payload is an open text-key map in the common CBOR profile. Encoding is RFC
8949 core deterministic CBOR (not length-first "canonical" ordering).
No routing, authorization, retries, conversation state machine, or L9/LLM
grounding is implied. Callers must bind identities to their authenticated
transport and enforce grants before acting on any envelope.
"""
from dataclasses import dataclass
from enum import StrEnum

from .codec import decode_profile, encode_profile

MAX_ENVELOPE_BYTES = 65_536
MAX_PAYLOAD_DEPTH = 16
MAX_PAYLOAD_VALUES = 1024
MAX_TEXT_BYTES = 8192
MAX_KEY_BYTES = 128

_FIELDS = ('performative', 'correlation_id', 'sender', 'recipient', 'payload')


class Performative(StrEnum):
    """Exact, case-sensitive vocabulary. Unknown values never fall back to INFORM."""

    REQUEST = 'REQUEST'
    AGREE = 'AGREE'
    REFUSE = 'REFUSE'
    INFORM = 'INFORM'
    PROPOSE = 'PROPOSE'
    ACCEPT = 'ACCEPT'
    REJECT = 'REJECT'
    COUNTER_PROPOSE = 'COUNTER_PROPOSE'
    QUERY = 'QUERY'
    SUBSCRIBE = 'SUBSCRIBE'
    PUBLISH = 'PUBLISH'


@dataclass
class Envelope:
    """A pairwise coordination record, independent of frozen router wire enums."""

    performative: Performative
    correlation_id: str
    sender: str
    recipient: str
    payload: dict


class Error(Exception):
    """Speech-act envelope codec error."""


class Bounds(Error):
    """Speech-act envelope exceeds a size or nesting bound."""


class InvalidCbor(Error):
    """Invalid core deterministic CBOR."""


class InvalidEnvelope(Error):
    """Invalid speech-act envelope schema or identity."""


class UnknownPerformative(Error):
    """Unknown speech-act performative."""


def _hex_id(value, length):
    return (
        type(value) is str
        and len(value) == length
        and value.isascii()
        and all(c.isdigit() or 'a' <= c <= 'f' for c in value)
    )


def _coglet_id(value):
    return type(value) is str and len(value) == 71 and value.startswith('coglet:') and _hex_id(value[7:], 64)


def _utf8_len(text, limit):
    if len(text) > limit:
        raise Bounds
    try:
        size = len(text.encode('utf-8'))
    except UnicodeEncodeError as exc:
        raise InvalidEnvelope from exc
    if size > limit:
        raise Bounds
    return size


def _payload_value(value, depth, values, budget):
    if depth > MAX_PAYLOAD_DEPTH or values[0] == 0:
        raise Bounds
    values[0] -= 1

    def charge(n):
        if n > budget[0]:
            raise Bounds
        budget[0] -= n

    charge(1)
    kind = type(value)
    if kind is str:
        charge(_utf8_len(value, MAX_TEXT_BYTES))
    elif kind is list:
        for item in value:
            _payload_value(item, depth + 1, values, budget)
    elif kind is dict:
        for key, item in value.items():
            if type(key) is not str:
                raise InvalidEnvelope
            charge(_utf8_len(key, MAX_KEY_BYTES) + 1)
            _payload_value(item, depth + 1, values, budget)
    elif kind is int:
        if not -(2**63) <= value < 2**64:
            raise InvalidEnvelope
    elif kind is not bool and value is not None:
        raise InvalidEnvelope


def _validate(envelope):
    try:
        Performative(envelope.performative)
    except ValueError as exc:
        raise UnknownPerformative from exc
    if (
        not _hex_id(envelope.correlation_id, 32)
        or not _coglet_id(envelope.sender)
        or not _coglet_id(envelope.recipient)
        or type(envelope.payload) is not dict
    ):
        raise InvalidEnvelope
    values = [MAX_PAYLOAD_VALUES - 1]
    budget = [MAX_ENVELOPE_BYTES - 1]
    for key, item in envelope.payload.items():
        if type(key) is not str:
            raise InvalidEnvelope
        size = _utf8_len(key, MAX_KEY_BYTES)
        if size + 1 > budget[0]:
            raise Bounds
        budget[0] -= size + 1
        _payload_value(item, 1, values, budget)


def encode(envelope):
    """Validate and encode exactly one envelope, without changing frozen messages."""
    _validate(envelope)
    record = {
        'performative': str(envelope.performative),
        'correlation_id': envelope.correlation_id,
        'sender': envelope.sender,
        'recipient': envelope.recipient,
        'payload': envelope.payload,
    }
    try:
        raw = encode_profile(record)
    except ValueError as exc:
        raise InvalidEnvelope from exc
    if len(raw) > MAX_ENVELOPE_BYTES:
        raise Bounds
    return raw


def decode(raw):
    """Decode exactly one canonical envelope.

    Unknown fields/performatives, duplicate keys, trailing bytes, nonshortest
    encodings and non-profile values are refused.
    """
    if type(raw) not in (bytes, bytearray):
        raise TypeError('envelope bytes required')
    if len(raw) > MAX_ENVELOPE_BYTES:
        raise Bounds
    try:
        value = decode_profile(bytes(raw))
    except ValueError as exc:
        raise InvalidCbor from exc
    if type(value) is not dict:
        raise InvalidEnvelope
    performative = value.get('performative')
    if type(performative) is not str:
        raise InvalidEnvelope
    try:
        performative = Performative(performative)
    except ValueError as exc:
        raise UnknownPerformative from exc
    if set(value) != set(_FIELDS):
        raise InvalidEnvelope
    correlation_id = value['correlation_id']
    sender = value['sender']
    recipient = value['recipient']
    payload = value['payload']
    if type(correlation_id) is not str or type(sender) is not str or type(recipient) is not str:
        raise InvalidEnvelope
    if type(payload) is not dict:
        raise InvalidEnvelope
    envelope = Envelope(performative, correlation_id, sender, recipient, payload)
    _validate(envelope)
    return envelope

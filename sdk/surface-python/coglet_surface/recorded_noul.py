"""Opt-in decoder for recorded host Noul results; not a wire protocol.

Import this module directly (it is not re-exported from ``coglet_surface``)::

    from coglet_surface.recorded_noul import screen_recorded_noul

It consumes the exact bytes returned by host ``coglet-llm`` ``decide::Journal::
replay_bytes`` (``crates/coglet-llm/src/decide.rs``): a JSON object with
``answers`` and ``usage``. It selects one *named* Noul answer, then applies the
existing :func:`coglet_surface.noul_screen.screen_noul` policy to the raw
integer P(true) (not max(P(true), P(false)) certainty).

The host record carries NO request ID. The caller owns correlation with the
original request, freshness, legality and grant checks; nothing here
authenticates a recording, calls a model, spends, or runs an effect.
"""
from __future__ import annotations

import json
from dataclasses import dataclass

from .decision import probability_millionths
from .noul_screen import ScreenFallback, ScreenProceed, ScreenSkip, screen_noul

# Same limits as host decide.rs: question names <= 256, option labels <= 1024.
MAX_RECORD_BYTES = 1_048_576
MAX_ANSWERS = 32
MAX_QUESTION_NAME_BYTES = 256
MAX_LABEL_BYTES = 1024
# root + usage + answers map + one per answer + one probability map per answer
# (answers and the root fit inside this; used only to stop hostile nesting early).
_MAX_OBJECTS = 3 + 2 * MAX_ANSWERS
_MAX_U64 = (1 << 64) - 1
_MAX_INT_DIGITS = 20

# Exact field sets the host serializer emits (result_json), by answer kind.
_KINDS = {
    'noul': frozenset({'kind', 'noul'}),
    'choice': frozenset({'kind', 'choice', 'probabilities', 'confidence'}),
    'score': frozenset({'kind', 'score', 'probabilities', 'confidence'}),
}


@dataclass(frozen=True)
class RecordedNoul:
    """A validated selected Noul answer plus the host's required usage metadata.

    ``p_true`` is integer millionths. Usage is reported, never interpreted as
    authority or a spend grant.
    """

    p_true: int
    input_tokens: int
    cost_microunits: int


def _label(value: object, name: str, limit: int) -> str:
    if type(value) is not str or not value or len(value) > limit:
        raise ValueError(f'{name} must be a nonempty string')
    try:
        size = len(value.encode('utf-8'))
    except UnicodeEncodeError:
        raise ValueError(f'{name} must be UTF-8') from None
    if size > limit:
        raise ValueError(f'{name} exceeds {limit} UTF-8 bytes')
    return value


def _uint(value: object, limit: int) -> int:
    # json yields bool for true/false; type() is deliberately exact.
    if type(value) is not int or not 0 <= value <= limit:
        raise ValueError('expected an exact in-range integer')
    return value


class _Pairs:
    """Object hook: refuse duplicate fields and bound the object count."""

    def __init__(self) -> None:
        self.objects = 0

    def __call__(self, pairs: list[tuple[str, object]]) -> dict[str, object]:
        self.objects += 1
        if self.objects > _MAX_OBJECTS:
            raise ValueError('too many JSON objects')
        result: dict[str, object] = {}
        for key, value in pairs:
            if key in result:
                raise ValueError('duplicate JSON field')
            result[key] = value
        return result


def _preflight(recorded: bytes) -> None:
    """Bound containers and encoded strings before JSON allocates values.

    Host result objects contain no arrays and nest at most four objects deep.
    A 1024-byte option label needs at most 6*1024 bytes as JSON escapes. Full syntax,
    decoded UTF-8 label limits and duplicate keys are checked below.
    """
    objects = depth = string_bytes = 0
    quoted = escaped = False
    for byte in recorded:
        if quoted:
            if byte == 34 and not escaped:
                quoted = False
                continue
            string_bytes += 1
            if string_bytes > 6 * MAX_LABEL_BYTES:
                raise ValueError('JSON string too long')
            if escaped:
                escaped = False
            elif byte == 92:
                escaped = True
        elif byte == 34:
            quoted, string_bytes = True, 0
        elif byte == 123:
            objects += 1
            depth += 1
            if objects > _MAX_OBJECTS or depth > 4:
                raise ValueError('too many or too deeply nested JSON objects')
        elif byte == 125:
            depth -= 1
        elif byte in (91, 93):
            raise ValueError('arrays are not host result values')


def _refuse_float(_text: str) -> object:
    raise ValueError('numbers must be integers')


def _refuse_constant(_text: str) -> object:
    raise ValueError('nonfinite number')


def _integer(text: str) -> int:
    # Host recordings are unsigned integers: no sign, bounded digit count.
    if not text.isascii() or not text.isdigit() or len(text) > _MAX_INT_DIGITS:
        raise ValueError('invalid integer')
    return int(text)


def _check_sibling(answer: object) -> None:
    """Shape-check an unselected answer; it is never routed or returned."""
    if (type(answer) is not dict or type(answer.get('kind')) is not str
            or answer['kind'] not in _KINDS):
        raise ValueError('unknown answer kind')
    if answer.keys() != _KINDS[answer['kind']]:
        raise ValueError('unknown or missing answer fields')
    if answer['kind'] == 'noul':
        _uint(answer['noul'], 1_000_000)
        return
    key = 'choice' if answer['kind'] == 'choice' else 'score'
    if answer['kind'] == 'choice':
        _label(answer[key], 'choice', MAX_LABEL_BYTES)
    else:
        _uint(answer[key], 254)
    _uint(answer['confidence'], 1_000_000)
    probabilities = answer['probabilities']
    if type(probabilities) is not dict or len(probabilities) > 255:
        raise ValueError('invalid probabilities')
    for label, mass in probabilities.items():
        _label(label, 'label', MAX_LABEL_BYTES)
        _uint(mass, 1_000_000)


def decode_recorded_noul(recorded: bytes, question: str) -> RecordedNoul:
    """Strictly decode host result bytes and select Noul answer ``question``.

    Raises ``ValueError`` for any refusal (no partial result): non-``bytes``
    input, over 1 MiB, invalid UTF-8, trailing/leading bytes, duplicate fields,
    unknown or missing fields, wrong kinds, bool/float/signed/out-of-range
    numbers, more than 32 answers, an absent selected question, or a selected
    answer that is not ``kind: noul``. ``question`` and answer names are
    nonempty UTF-8 labels of at most 256 bytes; no normalization occurs. The
    input bytes are never modified. Sibling answers are shape-checked only;
    Choice values and Choice/Score probability labels allow up to 1024 UTF-8 bytes.
    """
    _label(question, 'question', MAX_QUESTION_NAME_BYTES)
    if type(recorded) is not bytes or len(recorded) > MAX_RECORD_BYTES:
        raise ValueError('recording must be bytes of at most 1 MiB')
    # Host emits compact JSON: any leading/trailing byte (even whitespace) is
    # not a host recording. json.loads would otherwise tolerate whitespace.
    if not (recorded.startswith(b'{') and recorded.endswith(b'}')):
        raise ValueError('recording must be exactly one JSON object')
    _preflight(recorded)
    try:
        text = recorded.decode('utf-8')
        root = json.loads(
            text,
            object_pairs_hook=_Pairs(),
            parse_float=_refuse_float,
            parse_int=_integer,
            parse_constant=_refuse_constant,
        )
    except (UnicodeDecodeError, json.JSONDecodeError, RecursionError) as exc:
        raise ValueError('malformed recording') from exc
    if type(root) is not dict or root.keys() != {'answers', 'usage'}:
        raise ValueError('unknown or missing recording fields')
    answers, usage = root['answers'], root['usage']
    if type(answers) is not dict or not 1 <= len(answers) <= MAX_ANSWERS:
        raise ValueError('answers must hold 1..32 entries')
    if type(usage) is not dict or usage.keys() != {'input_tokens', 'cost_microunits'}:
        raise ValueError('unknown or missing usage fields')
    tokens = _uint(usage['input_tokens'], _MAX_U64)
    cost = _uint(usage['cost_microunits'], _MAX_U64)
    for name, answer in answers.items():
        _label(name, 'answer name', MAX_QUESTION_NAME_BYTES)
        _check_sibling(answer)
    selected = answers.get(question)
    if selected is None or selected['kind'] != 'noul':
        raise ValueError('selected question is absent or not a Noul answer')
    return RecordedNoul(probability_millionths(selected['noul']), tokens, cost)


def screen_recorded_noul(
    recorded: bytes | Exception, question: str, *, threshold: int
) -> ScreenProceed | ScreenSkip | ScreenFallback:
    """Decode a named Noul answer and apply :func:`screen_noul` to raw P(true).

    Invalid ``question`` or ``threshold`` raises ``ValueError`` (configuration)
    before the recording is looked at. An ``Exception`` instance (a backend or
    journal failure, never raised or inspected) and any undecodable recording
    return ``ScreenFallback``: never proceed, no partial result. Equality with
    the threshold proceeds. Proceed is a recommendation only: the caller still
    checks request correlation, freshness, legality and grants.
    """
    _label(question, 'question', MAX_QUESTION_NAME_BYTES)
    probability_millionths(threshold)
    if isinstance(recorded, Exception):
        return ScreenFallback()
    try:
        decoded = decode_recorded_noul(recorded, question)
    except ValueError:
        return ScreenFallback()
    return screen_noul(decoded.p_true, threshold=threshold)

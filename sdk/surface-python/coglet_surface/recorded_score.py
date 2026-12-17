"""Opt-in offline bridge from host Journal.replay_bytes to ScoreScale policy.

The result bytes contain no request ID. Decoding does not authenticate request
correlation, freshness, legality, grants, or permission to execute effects.
"""
from __future__ import annotations

import json

from .decision import Escalation, EscalationReason, _utf8_label, probability_millionths
from .score import ScoreAnswer, ScoreResult, ScoreScale

MAX_RECORD_BYTES = 1_048_576
MAX_QUESTIONS = 32
# Host result_json: root + answers + usage + 32 answers + 32 distributions.
_MAX_OBJECTS = 67
_MAX_MEMBERS = 9_000


def _preflight(raw: bytes) -> str:
    """Bound UTF-8, nesting, objects, members and strings before JSON allocation."""
    if len(raw) > MAX_RECORD_BYTES:
        raise ValueError('record too large')
    text = raw.decode('utf-8', errors='strict')
    depth = objects = members = 0
    quoted = escaped = False
    length = 0
    for char in text:
        if quoted:
            length += 1
            # A 1024-byte scalar string can use at most 6 JSON chars per byte.
            if length > 6 * 1024 + 1:
                raise ValueError('string too long')
            if escaped:
                escaped = False
            elif char == '\\':
                escaped = True
            elif char == '"':
                quoted = False
        elif char == '"':
            quoted, length = True, 0
        elif char == '{':
            depth += 1
            objects += 1
            if depth > 4 or objects > _MAX_OBJECTS:
                raise ValueError('object limit')
        elif char == '}':
            depth -= 1
        elif char in '[]':
            raise ValueError('host results contain no arrays')
        elif char in ',:':
            members += 1
            if members > 2 * _MAX_MEMBERS:
                raise ValueError('member limit')
    return text


def _object(pairs: list[tuple[str, object]]) -> dict[str, object]:
    if len(pairs) > 255:
        raise ValueError('object too wide')
    result: dict[str, object] = {}
    for key, value in pairs:
        if not _utf8_label(key) or key in result:
            raise ValueError('invalid or duplicate field')
        if type(value) is str and not _utf8_label(value):
            raise ValueError('invalid scalar string')
        result[key] = value
    return result


def _uint(token: str) -> int:
    if len(token) > 20 or token.startswith('-'):
        raise ValueError('not u64')
    value = int(token)
    if value > 2**64 - 1:
        raise ValueError('not u64')
    return value


def _not_integer(token: str) -> object:
    raise ValueError('host result numbers must be unsigned integers')


def _fields(value: object, fields: set[str]) -> dict:
    if type(value) is not dict or value.keys() != fields:
        raise ValueError('unexpected fields')
    return value


def _host_answer(value: object) -> dict:
    """Check host shape without claiming original-request validation."""
    if type(value) is not dict:
        raise ValueError('not an answer')
    kind = value.get('kind')
    if kind == 'noul':
        _fields(value, {'kind', 'noul'})
        probability_millionths(value['noul'])
        return value
    if kind not in ('choice', 'score'):
        raise ValueError('wrong kind')
    field = 'choice' if kind == 'choice' else 'score'
    _fields(value, {'kind', field, 'probabilities', 'confidence'})
    probability_millionths(value['confidence'])
    if kind == 'choice':
        if not _utf8_label(value[field]):
            raise ValueError('invalid choice')
    elif type(value[field]) is not int or not 0 <= value[field] <= 255:
        raise ValueError('invalid ordinal')
    distribution = value['probabilities']
    if type(distribution) is not dict or not 2 <= len(distribution) <= 255:
        raise ValueError('invalid distribution')
    if sum(probability_millionths(p) for p in distribution.values()) != 1_000_000:
        raise ValueError('invalid distribution sum')
    return value


def _decode(recorded: object, question: str, scale: ScoreScale) -> ScoreAnswer | Escalation:
    if isinstance(recorded, Exception):
        return Escalation(EscalationReason.BACKEND_ERROR)
    if type(recorded) is not bytes:
        return Escalation(EscalationReason.INVALID_ANSWER)
    try:
        root = json.loads(
            _preflight(recorded), object_pairs_hook=_object, parse_int=_uint,
            parse_float=_not_integer, parse_constant=_not_integer,
        )
        _fields(root, {'answers', 'usage'})
        usage = _fields(root['usage'], {'input_tokens', 'cost_microunits'})
        if any(type(n) is not int for n in usage.values()):
            raise ValueError('invalid usage')
        answers = root['answers']
        if type(answers) is not dict or not 1 <= len(answers) <= MAX_QUESTIONS:
            raise ValueError('invalid answer count')
        for value in answers.values():
            _host_answer(value)
        selected = answers[question]
        if selected['kind'] != 'score':
            raise ValueError('selected answer is not Score')
        answer = ScoreAnswer(
            selected['score'], selected['probabilities'].copy(), selected['confidence'],
        )
        validated = scale.select(answer, threshold=0)
        if isinstance(validated, Escalation):
            return validated
        return answer
    except (ValueError, TypeError, KeyError, UnicodeError, RecursionError):
        return Escalation(EscalationReason.INVALID_ANSWER)


def _configuration(question: str, scale: ScoreScale) -> None:
    if not _utf8_label(question) or type(scale) is not ScoreScale:
        raise ValueError('supply a bounded question name and caller-owned ScoreScale')


def decode_recorded_score(
    recorded: object, *, question: str, scale: ScoreScale,
) -> ScoreAnswer | Escalation:
    """Decode and fully validate one named Score, or refuse with no partial result.

    Accept exact bytes from host Journal.replay_bytes, or Exception for a failed
    backend operation. No envelopes, JSON strings, request IDs or floats are
    invented. All host answer shapes are checked; only the selected question is
    checked against caller-owned levels. Invalid configuration raises ValueError.
    Original bytes and scale are unchanged. A valid low-confidence answer can be
    decoded; use select_recorded_score to apply the existing confidence policy.
    """
    _configuration(question, scale)
    return _decode(recorded, question, scale)


def select_recorded_score(
    recorded: object, *, question: str, scale: ScoreScale, threshold: int,
) -> ScoreResult | Escalation:
    """Decode, validate, then confidence-route the recorded ordinal via ScoreScale.

    Low confidence, malformed/missing input, and backend failure retain distinct
    existing EscalationReason values. Never infers an ordinal from argmax or
    executes a level. Threshold units/default policy are unchanged (millionths;
    caller must supply a threshold). Equality succeeds, including tied scores.
    """
    _configuration(question, scale)
    probability_millionths(threshold)
    answer = _decode(recorded, question, scale)
    if isinstance(answer, Escalation):
        return answer
    return scale.select(answer, threshold=threshold)

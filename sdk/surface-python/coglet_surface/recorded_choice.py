"""Bounded caller-supplied host/mock result JSON; not a decide.ask transport.

No provenance, freshness, grant, legality or provider-calibration verification.
"""
from __future__ import annotations

import json
from typing import TypeVar

from .decision import (
    ChoiceAnswer, Escalation, EscalationReason, LegalMenu, Selected,
    probability_millionths,
)

T = TypeVar('T')
MAX_RECORD_BYTES = 1_048_576
MAX_RECORD_DEPTH = 64
MAX_RECORD_CONTAINERS = 4096
MAX_RECORDED_QUESTIONS = 32


def _preflight(text: str) -> None:
    # Count only structural delimiters, not braces inside JSON string literals.
    # Run before json.loads: the decoder must never see excessive nesting.
    depth = containers = 0
    quoted = escaped = False
    for char in text:
        if quoted:
            if escaped:
                escaped = False
            elif char == '\\':
                escaped = True
            elif char == '"':
                quoted = False
        elif char == '"':
            quoted = True
        elif char in '{[':
            depth += 1
            containers += 1
            if depth > MAX_RECORD_DEPTH or containers > MAX_RECORD_CONTAINERS:
                raise ValueError('recording exceeds structural limits')
        elif char in '}]':
            depth -= 1
            if depth < 0:
                raise ValueError('unbalanced recording')


def _object(pairs: list[tuple[str, object]]) -> dict[str, object]:
    result: dict[str, object] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate recording field')
        result[key] = value
    return result


def _reject_constant(value: str) -> None:
    raise ValueError('non-JSON numeric constant')


def _question_name(name: object) -> bool:
    if type(name) is not str or not name or len(name) > 256:
        return False
    try:
        return len(name.encode('utf-8')) <= 256
    except UnicodeEncodeError:
        return False


def select_recorded_choice(
    menu: LegalMenu[T], recording: object, *, question: str, threshold: int,
) -> Selected[T] | Escalation:
    """Select the exact original menu candidate from named host result JSON.

    Accept only plain str (UTF-8) or bytes, <=1 MiB, <=64 nested containers,
    <=4096 total containers. Duplicate keys anywhere and NaN/Infinity refuse.
    The root must have exactly answers and usage; answers has 1..32 named
    entries. Only the explicitly named Choice is decoded; other answers are not
    semantically validated. Usage is checked for shape/u64 types, not trusted as
    spend evidence. The chosen answer must have exactly the host Choice fields.

    Invalid question/threshold configuration raises ValueError. Invalid JSON or
    result shape returns INVALID_ANSWER. Validly shaped Choice data is routed
    exclusively by LegalMenu.select, including unoffered/low-confidence refusal.
    No I/O, callbacks, candidate execution, authentication or authorization.
    """
    if not _question_name(question):
        raise ValueError('question requires an explicit nonempty name <=256 UTF-8 bytes')
    probability_millionths(threshold)
    try:
        if type(recording) is bytes:
            if len(recording) > MAX_RECORD_BYTES:
                raise ValueError('recording exceeds byte limit')
            text = recording.decode('utf-8')
        elif type(recording) is str:
            if len(recording) > MAX_RECORD_BYTES:
                raise ValueError('recording exceeds byte limit')
            if len(recording.encode('utf-8')) > MAX_RECORD_BYTES:
                raise ValueError('recording exceeds byte limit')
            text = recording
        else:
            raise ValueError('recording must be plain JSON str or bytes')
        _preflight(text)
        result = json.loads(text, object_pairs_hook=_object, parse_constant=_reject_constant)
        if type(result) is not dict or result.keys() != {'answers', 'usage'}:
            raise ValueError('invalid result envelope')
        usage = result['usage']
        if (type(usage) is not dict
                or usage.keys() != {'input_tokens', 'cost_microunits'}
                or any(type(v) is not int or not 0 <= v < 2**64 for v in usage.values())):
            raise ValueError('invalid usage')
        answers = result['answers']
        if (type(answers) is not dict or not 1 <= len(answers) <= MAX_RECORDED_QUESTIONS
                or any(not _question_name(name) for name in answers)):
            raise ValueError('invalid answers')
        answer = answers.get(question)
        if (type(answer) is not dict
                or answer.keys() != {'kind', 'choice', 'probabilities', 'confidence'}
                or answer['kind'] != 'choice'):
            raise ValueError('missing named Choice answer')
        decoded = ChoiceAnswer(answer['choice'], answer['probabilities'], answer['confidence'])
    except (ValueError, UnicodeError, RecursionError):
        return Escalation(EscalationReason.INVALID_ANSWER)
    return menu.select(decoded, threshold=threshold)

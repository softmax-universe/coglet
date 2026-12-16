"""Pure opt-in export of local Choice/Score answers to offline calibration JSONL.

No provider, filesystem, correctness inference, or authority is supplied here.
"""
from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
import json

from .decision import ChoiceAnswer, LegalMenu, Selected
from .score import ScoreAnswer, ScoreResult, ScoreScale

MAX_CALIBRATION_RECORDS = 8192
MAX_CALIBRATION_BYTES = 8 * 1024 * 1024


@dataclass(frozen=True)
class CalibrationChoice:
    """Explicit decision/question identity, original menu, and local answer/error."""

    decision_id: str
    question: str
    menu: LegalMenu
    answer: object


@dataclass(frozen=True)
class CalibrationScore:
    """Explicit decision/question identity, original scale, and local answer/error."""

    decision_id: str
    question: str
    scale: ScoreScale
    answer: object


def _identity(value: object) -> bool:
    # Match tools.offline.calibration: Unicode scalar characters, not UTF-8
    # bytes. Do not normalize, strip, or invent version suffixes.
    return (type(value) is str and 1 <= len(value) <= 256
            and not any(0xD800 <= ord(char) <= 0xDFFF for char in value))


def collect_calibration_records(
    records: Sequence[CalibrationChoice | CalibrationScore],
) -> str:
    """Return complete deterministic JSONL, or raise ValueError with no output.

    Accept only a plain list/tuple of 0..8192 exact CalibrationChoice/Score
    records, exact LegalMenu/ScoreScale and local ChoiceAnswer/ScoreAnswer
    classes. Backend errors (including Exception answers), malformed answers,
    duplicate decision IDs, invalid identities and >8 MiB output refuse the
    entire batch. No input iterator, candidate, callback or backend is invoked.

    Identities follow the existing offline format: 1..256 Unicode scalar
    characters, case-sensitive and unnormalized. Callers must version question
    identities when semantics change; this cannot detect semantic name reuse.
    IDs identify answered questions, not multi-question calls.

    Existing selectors validate at threshold zero: low confidence, ties and
    non-argmax selections remain valid. Export only the reported confidence,
    never a distribution maximum, ordinal, label, payload or correctness guess.
    Rows sort by decision_id; fields sort by key; every row ends in a newline.
    Empty input yields empty text. No files are read/written and no statistics
    are computed. Caller authorization, freshness, legality, grants and effect
    checks remain independent; this helper grants no authority.
    """
    if type(records) not in (list, tuple) or len(records) > MAX_CALIBRATION_RECORDS:
        raise ValueError('calibration requires at most 8192 records in a plain list/tuple')
    rows = []
    seen = set()
    size = 0
    for record in records:
        if type(record) not in (CalibrationChoice, CalibrationScore):
            raise ValueError('calibration requires local Choice/Score records')
        if not _identity(record.decision_id) or not _identity(record.question):
            raise ValueError('calibration identities require 1..256 Unicode scalar characters')
        if record.decision_id in seen:
            raise ValueError('duplicate calibration decision identity')
        seen.add(record.decision_id)
        if isinstance(record, CalibrationChoice):
            if type(record.menu) is not LegalMenu or type(record.answer) is not ChoiceAnswer:
                raise ValueError('calibration requires a LegalMenu and local ChoiceAnswer')
        else:
            if type(record.scale) is not ScoreScale or type(record.answer) is not ScoreAnswer:
                raise ValueError('calibration requires a ScoreScale and local ScoreAnswer')
        # Bound the copy/work in the existing selector before entering it.
        distribution = record.answer.probabilities
        if type(distribution) is not dict or not 2 <= len(distribution) <= 255:
            raise ValueError('calibration requires a bounded local distribution')
        if isinstance(record, CalibrationChoice):
            selected = LegalMenu.select(record.menu, record.answer, threshold=0)
        else:
            selected = ScoreScale.select(record.scale, record.answer, threshold=0)
        if not isinstance(selected, (Selected, ScoreResult)):
            raise ValueError('invalid or failed calibration answer')
        line = json.dumps({
            'decision_id': record.decision_id,
            'question': record.question,
            'confidence_millionths': selected.confidence,
        }, ensure_ascii=True, allow_nan=False, sort_keys=True, separators=(',', ':')) + '\n'
        # ASCII escaping makes len equal UTF-8 bytes, including the newline.
        size += len(line)
        if size > MAX_CALIBRATION_BYTES:
            raise ValueError('calibration output exceeds 8 MiB')
        rows.append((record.decision_id, line))
    rows.sort(key=lambda row: row[0])
    return ''.join(line for _, line in rows)

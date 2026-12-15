"""Opt-in offline collection for tools/decision-eval/report.py; no I/O/effects.

Inputs are caller-owned recordings, not authenticated observations or authority.
Caller legality, freshness, grants, confidence routing and effect checks remain
independent. This module neither calls a model nor improves/calibrates its picks.
"""
from __future__ import annotations

from dataclasses import dataclass
import json

from .decision import LegalMenu, Selected

MAX_EVAL_PAIRS = 5_000
MAX_EVAL_BYTES = 4 * 1024 * 1024


@dataclass(frozen=True)
class RecordedChoice:
    """One presentation with its original menu and recorded ChoiceAnswer/error.

    Menu entries retain the caller's candidate objects, but collection reads only
    their stable labels. Each case must supply forward then exact reverse order,
    with the same truth label and case ID in both recordings. No normalization,
    sorting, reindexing or candidate callback is performed.
    """
    case_id: str
    menu: LegalMenu
    correct: str
    answer: object


def _label(value: object) -> bool:
    # The offline report has a narrower label contract than LegalMenu. Reject,
    # never shorten or normalize a host-valid label that cannot be reported.
    return (type(value) is str and 0 < len(value) <= 128
            and not value.isspace()
            and not any(0xD800 <= ord(char) <= 0xDFFF for char in value))


def collect_paired_choices(pairs: list[tuple[RecordedChoice, RecordedChoice]]) -> str:
    """Return report-compatible UTF-8 JSONL text only after validating ALL pairs.

    Accept a plain list/tuple of 1..5000 pairs (plain lists/tuples of two exact
    RecordedChoice records). Repeated case IDs, changed menus/truth, malformed
    or failed answers, and output exceeding 4 MiB raise ValueError. Nothing is
    written and no partial pair/batch is returned, including on late refusal.
    Caller inputs remain untouched; repeated calls replay without a backend.

    Existing LegalMenu.select validates the complete integer-millionth
    distribution and confidence at threshold=0. Valid low-confidence records and
    ties retain the recorded choice, even if it is not the distribution argmax.
    There is no threshold filtering, fallback, tie-break or skipped-case bias:
    confidence routing is a separate caller policy, not an evaluation pick.
    """
    if type(pairs) not in (list, tuple) or not 1 <= len(pairs) <= MAX_EVAL_PAIRS:
        raise ValueError('evaluation requires 1..5000 complete pairs')
    lines = []
    seen = set()
    size = 0
    for pair in pairs:
        if type(pair) not in (list, tuple) or len(pair) != 2:
            raise ValueError('evaluation requires forward/reverse pairs')
        forward, reverse = pair
        for record in pair:
            if type(record) is not RecordedChoice:
                raise ValueError('evaluation requires RecordedChoice records')
            if not _label(record.case_id) or not _label(record.correct):
                raise ValueError('invalid evaluation label')
            if type(record.menu) is not LegalMenu:
                raise ValueError('evaluation requires a LegalMenu')
            labels = record.menu.labels
            if (not 2 <= len(labels) <= 255 or not all(_label(x) for x in labels)
                    or len(set(labels)) != len(labels) or record.correct not in labels):
                raise ValueError('invalid evaluation menu or truth')
        if (forward.case_id != reverse.case_id or forward.correct != reverse.correct
                or forward.menu.labels != reverse.menu.labels[::-1]):
            raise ValueError('mismatched case, truth or reverse menu')
        if forward.case_id in seen:
            raise ValueError('duplicate evaluation case')
        seen.add(forward.case_id)
        for order, record in zip(('forward', 'reverse'), pair):
            selected = record.menu.select(record.answer, threshold=0)
            if not isinstance(selected, Selected):
                raise ValueError('invalid or failed recorded Choice answer')
            line = json.dumps({
                'case_id': record.case_id, 'order': order,
                'candidates': list(record.menu.labels), 'correct': record.correct,
                'choice': selected.label,
            }, ensure_ascii=True, allow_nan=False, separators=(',', ':')) + '\n'
            # ensure_ascii makes character count equal the emitted UTF-8 bytes.
            size += len(line)
            if size > MAX_EVAL_BYTES:
                raise ValueError('evaluation byte limit exceeded')
            lines.append(line)
    return ''.join(lines)

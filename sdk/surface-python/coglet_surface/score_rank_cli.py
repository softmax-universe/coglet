"""Offline exact ranking of caller-selected host Score recordings.

Opt-in module command only. No provider calls, candidate execution or authority.
See SCORE_RANK.md for the manifest and finite resource limits.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import stat
import sys
from typing import NoReturn

from .decision import Escalation
from .recorded_score import MAX_RECORD_BYTES, decode_recorded_score
from .score import ScoreScale
from .weighted_score import (
    MAX_CANDIDATES, MAX_CELLS, MAX_CRITERIA, Direction, ScoreCriterion,
    TiePolicy, WeightedScore,
)

MAX_MANIFEST_BYTES = 4 * 1024 * 1024
MAX_BATCH_BYTES = 16 * MAX_RECORD_BYTES
MAX_JSON_TOKENS = 100_000


def _read(path: Path, limit: int) -> bytes:
    # Nonblocking open + fstat refuse devices/FIFOs and bound read allocation even
    # when the caller replaces or grows a file. Never open an output path.
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
    with os.fdopen(fd, 'rb') as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_size > limit:
            raise ValueError('input limit')
        raw = stream.read(limit + 1)
    if len(raw) > limit:
        raise ValueError('input limit')
    return raw


def _pairs(pairs: list[tuple[str, object]]) -> dict:
    result: dict = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate field')
        result[key] = value
    return result


def _integer(token: str) -> int:
    if len(token) > 10:
        raise ValueError('integer limit')
    return int(token)


def _reject(token: str) -> object:
    raise ValueError('integer required')


def _manifest(raw: bytes) -> object:
    text = raw.decode('utf-8', errors='strict')
    depth = tokens = length = 0
    quoted = escaped = False
    # Bound structural allocations and recursion before json.loads; byte size
    # also bounds whitespace and scalar work. Strings include escaped paths.
    for char in text:
        if quoted:
            length += 1
            if length > 6 * 4096 + 1:
                raise ValueError('string limit')
            if escaped:
                escaped = False
            elif char == '\\':
                escaped = True
            elif char == '"':
                quoted = False
        elif char == '"':
            quoted, length = True, 0
            tokens += 1
        elif char in '[{':
            depth += 1
            tokens += 1
            if depth > 5:
                raise ValueError('depth limit')
        elif char in ']}':
            depth -= 1
        elif char in ',:':
            tokens += 1
        if tokens > MAX_JSON_TOKENS:
            raise ValueError('token limit')
    return json.loads(text, object_pairs_hook=_pairs, parse_int=_integer,
                      parse_float=_reject, parse_constant=_reject)


def _fields(value: object, fields: set[str]) -> dict:
    if type(value) is not dict or value.keys() != fields:
        raise ValueError('unexpected fields')
    return value


def _list(value: object, minimum: int, maximum: int) -> list:
    if type(value) is not list or not minimum <= len(value) <= maximum:
        raise ValueError('list limit')
    return value


def rank(manifest: Path) -> dict:
    root = _fields(_manifest(_read(manifest, MAX_MANIFEST_BYTES)),
                   {'candidate_ids', 'criteria', 'tie_policy', 'recordings'})
    ids = _list(root['candidate_ids'], 2, MAX_CANDIDATES)
    configs = _list(root['criteria'], 1, MAX_CRITERIA)
    if len(ids) * len(configs) > MAX_CELLS:
        raise ValueError('cell limit')
    criteria = []
    for config in configs:
        c = _fields(config, {'question_id', 'levels', 'weight', 'direction', 'threshold'})
        criteria.append(ScoreCriterion(c['question_id'], ScoreScale(c['levels']),
                                       c['weight'], Direction(c['direction']), c['threshold']))
    policy = WeightedScore(criteria, ids, tie_policy=TiePolicy(root['tie_policy']))
    recordings = _fields(root['recordings'], set(ids))
    questions = {c.question_id for c in criteria}
    # Validate the entire manifest before touching any evidence. One explicit
    # file per cell; the same multi-question file may be named in several cells.
    for candidate in ids:
        row = _fields(recordings[candidate], questions)
        for path in row.values():
            if (type(path) is not str or not path or '\x00' in path
                    or len(path.encode('utf-8')) > 4096):
                raise ValueError('invalid path')
    answers = []
    remaining = MAX_BATCH_BYTES
    for candidate in ids:
        row = []
        for criterion in criteria:
            path = manifest.parent / recordings[candidate][criterion.question_id]
            raw = _read(path, min(MAX_RECORD_BYTES, remaining))
            remaining -= len(raw)
            answer = decode_recorded_score(raw, question=criterion.question_id,
                                           scale=criterion.scale)
            row.append((criterion.question_id, answer))
        answers.append((candidate, row))
    result = policy.aggregate(answers)
    if isinstance(result, Escalation):
        return {'kind': 'escalation', 'reason': result.reason.value}
    return {'kind': 'ranking', 'ranking': [
        {'candidate_id': r.candidate_id, 'numerator': r.value.numerator,
         'denominator': r.value.denominator} for r in result.ranking
    ], 'tied': list(result.tied), 'winner': result.winner}


class _Parser(argparse.ArgumentParser):
    def error(self, message: str) -> NoReturn:
        self.exit(2, 'score_rank: invalid arguments\n')


def main() -> int:
    parser = _Parser(description=__doc__)
    parser.add_argument('manifest', type=Path)
    args = parser.parse_args()
    try:
        result = rank(args.manifest)
        output = json.dumps(result, ensure_ascii=True, sort_keys=True, separators=(',', ':'))
    except (OSError, ValueError, TypeError, KeyError, RecursionError, UnicodeError):
        print('score_rank: invalid input', file=sys.stderr)
        return 2
    # Only one complete result, after all cells are validated; no paths, raw
    # recordings, distributions or usage data are published.
    print(output)
    return 1 if result['kind'] == 'escalation' else 0


if __name__ == '__main__':
    raise SystemExit(main())

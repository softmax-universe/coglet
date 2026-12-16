"""Opt-in, trace-grounded offline trials; no actions, models or installs run here.

The caller owns recording authenticity, current grants and all eventual effects.
This private JSON shape mirrors the Go SDK trial, not a wire/ABI or admission
format. Content hashes identify JSON only, never authority or runtime /data.
"""
from copy import deepcopy
from dataclasses import dataclass
from hashlib import sha256
import json
import math
import re
from typing import NoReturn

_MAX_BYTES = 65536
_NAME = re.compile(r'[a-zA-Z][a-zA-Z0-9_]{0,63}\Z')
_OP = re.compile(r'[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*\Z')
_HASH = re.compile(r'sha256:[0-9a-f]{64}\Z')


def _refuse() -> NoReturn:
    raise ValueError('invalid or ungrounded skill capsule JSON')


def _number(n):
    # Binary64, matching Go/Node: fixed notation in [1e-6, 1e21), otherwise
    # shortest exponential notation, no exponent zero padding, negative zero = 0.
    if not math.isfinite(n):
        _refuse()
    if n == 0:
        return '0'
    text = repr(n).lower()
    mantissa, _, exponent = text.partition('e')
    exp = int(exponent or '0')
    if 1e-6 <= abs(n) < 1e21:
        if not exponent:
            return text.removesuffix('.0')
        sign = '-' if n < 0 else ''
        digits = mantissa.lstrip('-').replace('.', '')
        point = 1 + exp
        if point <= 0:
            return sign + '0.' + '0' * -point + digits
        if point >= len(digits):
            return sign + digits + '0' * (point - len(digits))
        return sign + digits[:point] + '.' + digits[point:]
    return mantissa.removesuffix('.0') + 'e' + ('+' if exp >= 0 else '') + str(exp)


def _canonical(v):
    if isinstance(v, dict):
        keys = sorted(v, key=lambda k: k.encode('utf-16-be'))
        return '{' + ','.join(_canonical(k) + ':' + _canonical(v[k]) for k in keys) + '}'
    if isinstance(v, list):
        return '[' + ','.join(_canonical(x) for x in v) + ']'
    if type(v) is float:
        return _number(v)
    return json.dumps(v, ensure_ascii=False, separators=(',', ':'), allow_nan=False)


def _bounded(v):
    if len(_canonical(v).encode('utf-8')) > _MAX_BYTES:
        _refuse()
    return v


def _digest(v):
    return 'sha256:' + sha256(_canonical(v).encode('utf-8')).hexdigest()


def _pairs(items):
    result = {}
    for k, v in items:
        if k in result:
            _refuse()
        result[k] = v
    return result


def _json_tree(v, depth=0):
    if depth > 128:
        _refuse()
    if isinstance(v, str):
        v.encode('utf-8', 'strict')  # Reject lone surrogates, including keys.
    elif isinstance(v, dict):
        for k, x in v.items():
            _json_tree(k, depth)
            _json_tree(x, depth + 1)
    elif isinstance(v, list):
        for x in v:
            _json_tree(x, depth + 1)
    elif type(v) is float and not math.isfinite(v):
        _refuse()


def _decode(raw):
    if type(raw) is not bytes or len(raw) > _MAX_BYTES:
        _refuse()
    try:
        value = json.loads(raw.decode('utf-8'), object_pairs_hook=_pairs,
                           parse_int=float, parse_float=float,
                           parse_constant=lambda _: _refuse())
        _json_tree(value)
        return _bounded(value)
    except (ValueError, UnicodeError, RecursionError, OverflowError):
        _refuse()


def _keys(v, *keys):
    if type(v) is not dict or v.keys() != set(keys):
        _refuse()


def _name(v):
    if (type(v) is not str or not _NAME.fullmatch(v)
            or v in ('constructor', 'prototype', '__proto__')):
        _refuse()


def _path(v):
    if type(v) is not list or not 1 <= len(v) <= 16:
        _refuse()
    for part in v:
        _name(part)


def _parameters(schema, params):
    if type(schema) is not dict or not 1 <= len(schema) <= 32:
        _refuse()
    if type(params) is not dict or schema.keys() != params.keys():
        _refuse()
    for k, t in schema.items():
        _name(k)
        v = params[k]
        if t == 'string' and type(v) is str:
            continue
        if t == 'boolean' and type(v) is bool:
            continue
        if t == 'integer' and type(v) is float and v.is_integer() and abs(v) <= 9007199254740991:
            continue
        _refuse()


def _expression(e, schema, used, depth=0):
    if type(e) is not dict or len(e) != 1 or depth > 16:
        _refuse()
    tag, v = next(iter(e.items()))
    if tag == 'param':
        _name(v)
        if v not in schema:
            _refuse()
        used.add(v)
    elif tag == 'state':
        _path(v)
    elif tag == 'record':
        if type(v) is not dict:
            _refuse()
        for k, x in v.items():
            _name(k)
            _expression(x, schema, used, depth + 1)
    elif tag != 'literal':
        _refuse()


def _region(r, schema, used):
    _keys(r, 'op', 'args', 'pre', 'post', 'writes')
    op = r['op']
    if (type(op) is not str or not _OP.fullmatch(op)
            or op.startswith(('llm.', 'manage.', 'factory.'))):
        _refuse()
    _expression(r['args'], schema, used)
    for key in ('pre', 'post', 'writes'):
        entries = r[key]
        if type(entries) is not list or not 1 <= len(entries) <= 32:
            _refuse()
        field = 'value' if key == 'writes' else 'equals'
        for entry in entries:
            _keys(entry, 'path', field)
            _path(entry['path'])
            _expression(entry[field], schema, used)


def _read(state, path):
    for k in path:
        if type(state) is not dict or k not in state:
            _refuse()
        state = state[k]
    return state


def _eval(e, params, state):
    tag, v = next(iter(e.items()))
    if tag == 'param':
        value = params[v]
    elif tag == 'state':
        value = _read(state, v)
    elif tag == 'literal':
        value = v
    else:
        value = {k: _eval(x, params, state) for k, x in v.items()}
    return deepcopy(_bounded(value))


def _matches(guards, params, state):
    try:
        return all(_canonical(_read(state, g['path'])) ==
                   _canonical(_eval(g['equals'], params, state)) for g in guards)
    except (ValueError, RecursionError):
        return False


def _advance(r, params, state):
    if not _matches(r['pre'], params, state):
        return None, None, 'precondition'
    try:
        staged = deepcopy(state)
        # Every RHS and the action args read entry state, not earlier writes.
        for w in r['writes']:
            parent = _read(staged, w['path'][:-1])
            if type(parent) is not dict:
                _refuse()
            parent[w['path'][-1]] = _eval(w['value'], params, state)
        _bounded(staged)
        if not _matches(r['post'], params, staged):
            return None, None, 'postcondition'
        return staged, _eval(r['args'], params, state), None
    except (ValueError, RecursionError):
        return None, None, 'state binding'


@dataclass(frozen=True)
class SkillCapsuleAction:
    """Offline description only; never dispatched."""
    op: str
    args: object


@dataclass(frozen=True)
class SkillCapsuleResidual:
    """Explicit source fallback data; not a model request or permission."""
    op: str
    instructions: str
    source_skill: str
    region: int
    reason: str
    params: dict
    state: dict


@dataclass(frozen=True)
class SkillCapsuleResult:
    """Independent snapshots; prior successful regions remain committed offline."""
    status: str
    state: dict
    state_hash: str
    actions: tuple[SkillCapsuleAction, ...]
    residual: SkillCapsuleResidual | None


class SkillCapsule:
    """Compile caller-supplied successful JSON bytes, refusing without output.

    64 KiB raw/expanded JSON; 2..64 regions; 1..32 parameters, pre/post guards
    and writes; 1..16 path parts; expression depth <=16, input JSON depth <=128;
    residual instructions <=4000 UTF-16 units. All slots must be used. Duplicate
    keys, invalid Unicode, unknown fields and discontinuous/ungrounded archives
    raise ValueError. The caller must not modify private attributes.
    """
    __slots__ = ('__trace', '__digest')

    def __init__(self, recorded: bytes):
        t = _decode(recorded)
        _keys(t, 'sourceSkill', 'parameters', 'bindings', 'steps', 'residual')
        if type(t['sourceSkill']) is not str or not _HASH.fullmatch(t['sourceSkill']):
            _refuse()
        _parameters(t['parameters'], t['bindings'])
        steps = t['steps']
        if type(steps) is not list or not 2 <= len(steps) <= 64:
            _refuse()
        residual = t['residual']
        _keys(residual, 'op', 'instructions')
        text = residual['instructions']
        if (residual['op'] != 'llm.complete' or type(text) is not str
                or not text.strip() or len(text.encode('utf-16-be')) > 8000):
            _refuse()
        used = set()
        previous = None
        for i, step in enumerate(steps):
            _keys(step, 'region', 'recorded')
            _region(step['region'], t['parameters'], used)
            observed = step['recorded']
            _keys(observed, 'args', 'before', 'after')
            if type(observed['before']) is not dict:
                _refuse()
            if i and _canonical(previous) != _canonical(observed['before']):
                _refuse()
            state, args, reason = _advance(step['region'], t['bindings'], observed['before'])
            if (reason or _canonical(args) != _canonical(observed['args'])
                    or _canonical(state) != _canonical(observed['after'])):
                _refuse()
            previous = observed['after']
        if used != t['parameters'].keys():
            _refuse()
        self.__trace = t
        self.__digest = _digest(t)

    @property
    def trace_digest(self) -> str:
        """Content identity only; does not authenticate the source archive."""
        return self.__digest

    def replay(self, params: bytes, initial_state: bytes) -> SkillCapsuleResult:
        """Pure trial; invalid JSON/bindings raise ValueError with no result.

        A failed region emits no action or writes; returns explicit residual
        data and its entry state, preserving earlier offline region results.
        Inputs and all result snapshots are independently owned. No I/O occurs.
        """
        t = self.__trace
        bindings = _decode(params)
        _parameters(t['parameters'], bindings)
        state = _decode(initial_state)
        if type(state) is not dict:
            _refuse()
        actions = []
        residual = None
        for i, step in enumerate(t['steps']):
            next_state, args, reason = _advance(step['region'], bindings, state)
            if reason:
                residual = SkillCapsuleResidual(
                    'llm.complete', t['residual']['instructions'], t['sourceSkill'],
                    i, reason, deepcopy(bindings), deepcopy(state))
                break
            state = next_state
            actions.append(SkillCapsuleAction(step['region']['op'], args))
        return SkillCapsuleResult('residual' if residual else 'completed', state,
                                  _digest(state), tuple(actions), residual)


def compile_skill_capsule(recorded: bytes) -> SkillCapsule:
    """Compile an explicitly supplied recording; no automatic hook/admission."""
    return SkillCapsule(recorded)

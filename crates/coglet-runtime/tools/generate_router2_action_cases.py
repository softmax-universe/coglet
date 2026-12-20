#!/usr/bin/env python3
"""Neutral router2 `hub.actions` logical-expiry case and independent durable expectations.

Spec inputs (not implementation outputs): spec/conventions.md `action` says the deadline is an
exclusive expiry instant in logical microseconds of the RECEIVING runtime epoch, zero is
already expired, retry lookup precedes fresh expiry checks; spec/hub-protocol.md says an
immediate rejection is terminal, never an outcome, and that expired actions are never
dispatched. This case proves expiry of the ACTION, not of a grant or delegation:

* every grant/delegation stays valid (expires = router wall seconds + 1000) through the
  expiry rejections, and the same actor's same-envelope non-expired action is treated
  differently (deadline numerically BELOW the router wall-clock seconds value, so a
  wall-clock-confusing receiver would expire it);
* a foreign actor and an actually grant-expired authority both yield `permission_denied`
  with no custody, never the action-expired accept;
* the independent expectation is the whole durable receiver state at three points
  (immediately before the non-expired control, immediately before the healing native step,
  and at retirement) over an actual native counter run: one `rejected_actions` row per
  original expired request carrying the exact request and a closed `action-accept`, no
  dispatch/order/outcome/journal/operation/audit/wake side effects, and a healing step that
  still executes natively with exactly the expected count/log/journal bytes.

`generate()` writes the wasm-independent hub2 schedule. `expected(wasm)` reuses the native
lifecycle expectation for the counter steps (patched to the native-only schedule) and adds
the action custody. Nothing is derived from an observed reply.
"""
from pathlib import Path
import argparse
import importlib.util
import json
import sys

ROOT = Path(__file__).resolve().parents[3]
_spec = importlib.util.spec_from_file_location(
    'router2_native_inputs', Path(__file__).with_name('generate_router2_native_cases.py'))
assert _spec is not None and _spec.loader is not None
native = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(native)
base = native.base

HUB, TARGET, ACTOR = native.HUB, native.TARGET, native.ACTOR
FOREIGN = base.FOREIGN
cid, send, request = native.cid, native.send, native.request
match, reply, error = native.match, native.reply, native.error

CASE = 'action-expired-current'
CASES = (CASE,)
# hub.actions is added to the native lifecycle grants; delegation methods follow.
METHODS = tuple(native.LIFECYCLE_METHODS) + ('hub.actions',)
CAPABILITY = 'test.move'
# Logical microseconds in the RECEIVING runtime epoch (first supervised sample = time 0).
EXPIRED_ZERO, EXPIRED_ONE = 0, 1
# 1000 s of runtime epoch: far beyond any real elapsed time of this run, yet numerically below
# the router's wall-clock seconds value, so wall-clock/epoch confusion would expire it.
NOT_EXPIRED = 1_000_000_000
ROUTER_WALL_SECONDS = 1_800_000_000
GRANT_LIFETIME = 1000
MESSAGE_PLACEHOLDER = 'Runtime deadline expired before admission'  # complete original rejection
assert EXPIRED_ZERO < EXPIRED_ONE < NOT_EXPIRED < ROUTER_WALL_SECONDS

OP = dict(expired0=0x40, expired1=0x43, control=0x48, foreign=0x4b, late_ok=0x4c, late_expired=0x4d)
STEP1 = 0x15


def act(op, action_id, corr, deadline, actor=ACTOR, args=None):
    body = dict(id=cid(action_id), coglet=TARGET, capability=CAPABILITY, args=args or {},
                deadline=deadline, correlation_id=cid(corr))
    return request(op, 'hub.actions', dict(action=body), actor)


def accepted_false(op, req):
    a = req['params']['action']
    return reply(op, **{'result.accepted': False, 'result.id': a['id'],
                        'result.correlation_id': a['correlation_id'],
                        'result.error.code': 'deadline_exceeded', 'result.error.retryable': False})


def schedule():
    e0 = act(OP['expired0'], 0x41, 0x42, EXPIRED_ZERO)
    e1 = act(OP['expired1'], 0x44, 0x45, EXPIRED_ONE)
    changed = act(OP['expired0'], 0x41, 0x42, EXPIRED_ZERO, args={'different': True})
    ctl = act(OP['control'], 0x49, 0x4a, NOT_EXPIRED)
    foreign = act(OP['foreign'], 0x4e, 0x4f, EXPIRED_ZERO, actor=FOREIGN)
    late_ok = act(OP['late_ok'], 0x50, 0x51, NOT_EXPIRED)
    late_expired = act(OP['late_expired'], 0x52, 0x53, EXPIRED_ZERO)
    pause, step0, step1 = request(0x12, 'manage.pause'), request(0x13, 'manage.step'), request(STEP1, 'manage.step')
    return [
        # Baseline: actual native counter step zero, then pause.
        send(request(0x10, 'hub.start')), native.applied(0x10, 0),
        send(pause), native.applied(0x12, 0),
        send(step0), native.stepped(0x13, 0),
        *native.read(0x1a, '/data/count', native.counter_text(1)),
        # Expired (zero, then minimal positive) under valid grants: terminal accept, no outcome.
        send(e0), accepted_false(OP['expired0'], e0),
        send(e0), accepted_false(OP['expired0'], e0),  # exact original-ID retry: same accept
        send(e1), accepted_false(OP['expired1'], e1),
        send(changed), error(OP['expired0'], 'conflict'),  # changed envelope under the original ID
        *native.status(0x46, 'paused', 0),
        *native.read(0x47, '/data/count', native.counter_text(1)),
        # Paired authorized non-expired control: same actor/grants/envelope but a live deadline.
        # The rejection-only receiver path refuses (it fabricates no adapter admission): closed
        # retryable `unavailable`, and it creates NO custody.
        send(ctl), error(OP['control'], 'unavailable'),
        send(foreign), error(OP['foreign'], 'permission_denied'),
        # Healing control: the receiver still executes the next actual native step.
        send(step1), native.stepped(STEP1, 1),
        *native.status(0x16, 'paused', 1),
        *native.read(0x17, '/data/count', native.counter_text(2)),
        *native.read(0x18, '/logs/events.jsonl', native.log_text(2)),
        send(e0), accepted_false(OP['expired0'], e0),  # retry lookup after progress precedes expiry
        # The authority clock then passes the grants' real expiry: permission_denied for a live AND a
        # zero deadline, never the action-expired accept.
        send(late_ok), error(OP['late_ok'], 'permission_denied'),
        send(late_expired), error(OP['late_expired'], 'permission_denied'),
    ]


DESCRIPTION = (
    'Actual hub.actions at the DeviceHandler after a native counter step: deadlines 0 and 1 (receiving-runtime '
    'epoch) get a terminal accepted=false deadline_exceeded accept under valid grants, retained with the exact '
    'request and without dispatch, outcome, journal, audit or receipt effects; original-ID retry returns the same '
    'accept and a changed envelope conflicts. A live-deadline control (numerically below the router wall-clock '
    'seconds) and a foreign actor create no custody; the next native step still executes. After the authority '
    'clock passes the grants, live and zero deadlines are permission_denied, so grant expiry is not action expiry. '
    'Trusted-local raw sender seam, not Kernel sender policy or an adapter admission.')


def generate():
    body = dict(name=CASE, peer_role='hub', fixtures=['hub2.' + CASE], description=DESCRIPTION,
                timeout_ms=30000, steps=schedule())
    base.dump(ROOT / 'conformance/hub2' / f'{CASE}.json', body)


# ---------------------------------------------------------------- expectations


def sends(steps):
    return [s['send'] for s in steps if 'send' in s]


def classify(steps):
    """(op, nth, kind) per hub.actions send, from the schedule alone.

    expired     first send of an authorized expired action: terminal rejection + custody row
    retry       identical later send of an original ID: the same accept, no new custody
    conflict    original ID, changed envelope: `conflict`, no custody
    control     authorized live deadline: `unavailable`, no custody
    foreign     unprovisioned actor: `permission_denied`, no custody
    grant-expired  grants past real expiry: `permission_denied` for live and zero deadlines
    """
    out, count, originals = [], {}, {}
    for req in sends(steps):
        if req['method'] != 'hub.actions':
            continue
        op = req['correlation_id']
        count[op] = count.get(op, 0) + 1
        a = req['params']['action']
        if op in (cid(OP['late_ok']), cid(OP['late_expired'])):
            kind = 'grant-expired'
        elif req['context']['actor'] != ACTOR:
            kind = 'foreign'
        elif op in originals:
            kind = 'retry' if originals[op] == req else 'conflict'
        elif a['deadline'] in (EXPIRED_ZERO, EXPIRED_ONE):
            kind = 'expired'
        else:
            kind = 'control'
        originals.setdefault(op, req)
        out.append(dict(op=op, nth=count[op], kind=kind))
    return out


def rejected_rows(steps):
    rows = {}
    kinds = classify(steps)
    for req, item in zip((r for r in sends(steps) if r['method'] == 'hub.actions'), kinds):
        if item['kind'] != 'expired':
            continue
        a = req['params']['action']
        rows[req['correlation_id']] = dict(request=req, accept=dict(
            id=a['id'], correlation_id=a['correlation_id'], accepted=False,
            error=dict(code='deadline_exceeded', message=MESSAGE_PLACEHOLDER, retryable=False)))
    return rows


def state_after(steps, wasm):
    """Whole durable expectation after a schedule prefix: native counter state plus action custody."""
    saved = native.schedules
    native_only = [s for s in steps if 'send' not in s or s['send']['method'] != 'hub.actions']
    setattr(native, 'schedules', lambda: {native.CASES[0]: native_only})
    try:
        want = native.expected(native.CASES[0], wasm)
    finally:
        setattr(native, 'schedules', saved)
    want['receiver']['rejected_actions'] = rejected_rows(steps)
    want['lifecycle_methods'] = list(METHODS)
    return want


def expected(wasm):
    steps = schedule()
    # The live original WAL must match the whole expectation immediately before each of these
    # sends: before the first rejection, before the second, before the live control, before the
    # healing native step (after control and foreign probes) and before the grant-expiry probes.
    marks = {}
    count = {}
    for i, s in enumerate(steps):
        if 'send' not in s:
            continue
        req = s['send']
        op = req['correlation_id']
        count[op] = count.get(op, 0) + 1
        key = f'{op}#{count[op]}'
        if (op, count[op]) in {(cid(OP['expired0']), 1), (cid(OP['expired1']), 1), (cid(OP['control']), 1),
                               (cid(STEP1), 1), (cid(OP['late_ok']), 1)}:
            marks[key] = state_after(steps[:i], wasm)
    final = state_after(steps, wasm)
    final.update(
        checkpoints=marks, action_frames=classify(steps),
        grant_expiry=dict(before=cid(OP['late_ok']), authority_seconds=ROUTER_WALL_SECONDS + GRANT_LIFETIME + 1000),
        router_wall_seconds=ROUTER_WALL_SECONDS, grant_lifetime=GRANT_LIFETIME,
        expired_deadlines=[EXPIRED_ZERO, EXPIRED_ONE], live_deadline=NOT_EXPIRED, foreign_actor=FOREIGN)
    return final


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--expected', action='store_true')
    parser.add_argument('--wasm')
    args = parser.parse_args()
    if args.expected:
        if not args.wasm:
            parser.error('--expected needs --wasm')
        json.dump(expected(Path(args.wasm).read_bytes()), sys.stdout, sort_keys=True)
        return
    generate()


if __name__ == '__main__':
    main()

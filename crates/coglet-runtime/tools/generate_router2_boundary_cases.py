#!/usr/bin/env python3
"""Real native active-boundary inputs and independent receipt/files expectations.

No observed wire response or production state supplies an expected value. The
busy Wasm is an input artifact: step zero commits, later steps hit a wall budget.
This is not a releasable mock-engine latch or sender-policy qualification.
"""
from pathlib import Path
import argparse
import importlib.util
import json
import sys
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location('native_inputs', Path(__file__).with_name('generate_router2_native_cases.py'))
assert spec is not None and spec.loader is not None
native = importlib.util.module_from_spec(spec)
spec.loader.exec_module(native)
base = native.base
CASE = 'native-inbox-boundary-queued'
HUB, TARGET, ACTOR = native.HUB, native.TARGET, native.ACTOR
cid = native.cid
METHODS = (*native.LIFECYCLE_METHODS, 'hub.inbox', 'hub.cancel')
START, PAUSE, FIRST, HOLD = 0x10, 0x12, 0x13, 0x15
INBOX, CANCEL = 0x0f, 0x22


def request(op, method, params=None, **kw):
    value = native.request(op, method, params, **kw)
    if op == HOLD:
        value["timeout_ms"] = 12000  # real 4s guest plus publication margin
    return value


def receipt(op, state, step=None, error=None):
    return dict(operation_id=cid(op), state=state, step=step, error=error)


def inbox():
    message_id = 'ff' * 16
    event = dict(source=ACTOR, kind='hub.note', seq=0, logical_time=0,
                 payload=dict(text='hello\nworld'), correlation_id=message_id)
    req = request(INBOX, 'hub.inbox', dict(message=dict(id=message_id, sender=ACTOR, event=event), actor=ACTOR))
    del req['context']
    return req


def cancel():
    return request(CANCEL, 'hub.cancel', dict(operation_id=cid(INBOX)))


def schedules():
    queued, cancelled = receipt(INBOX, 'queued'), receipt(INBOX, 'cancelled')
    foreign = request(0x24, 'hub.cancel', dict(operation_id=cid(INBOX)), actor=base.FOREIGN)
    return [base.send(inbox()), native.reply(INBOX, result=queued),
            base.send(inbox()), native.reply(INBOX, result=queued),
            base.send(foreign), native.error(0x24, 'not_found'),
            base.send(cancel()), native.reply(CANCEL, result=cancelled),
            base.send(cancel()), native.reply(CANCEL, result=cancelled)]


def manifest():
    value = native.manifest()
    value['budgets'] = dict(compute_mode=value['budgets']['compute_mode'], compute=2000000000,
                            memory_pages=2, host_bytes=1048576, wall_time_us=4000000, max_events=1)
    return value


def expected(wasm):
    m = manifest()
    record = dict(version='2.0', source_tree='ab'*32, recipe_sha256='11'*32,
                  policy_sha256='22'*32, transform_sha256='33'*32,
                  original_sha256=native.sha(wasm), rewritten_sha256=native.sha(wasm))
    code = {'bin/step.wasm': wasm, 'build/provenance.cbor': native.wire.encode(record),
            'manifest.json': json.dumps(m, separators=(',', ':')).encode()}
    files = {'/code/'+p: raw for p, raw in code.items()}
    snapshot = native.snapshot_tree(files)
    scope = lambda method: dict(actor=ACTOR, method=method)
    rec: dict[str, Any] = dict(active_step=None, retired_wakes=[], cancellations={}, rejected_actions={},
               operations={}, pending=[], messages={}, audit=[])
    def audit(op, method, outcome, step=0):
        rec['audit'].append(dict(operation_id=cid(op), actor=ACTOR, ticket=None, method=method,
                                 target=TARGET, step=step, before_hash=snapshot, after_hash=snapshot, outcome=outcome))
    def operation(op, method, state, step=None, response=None, trace=False, req=None):
        req = req or request(op, method)
        value = dict(response=response, intent=native.intent(req), request=req, scope=scope(method),
                     receipt=receipt(op, state, step))
        if trace:
            value['completed_trace'] = native.TRACE
        rec['operations'][cid(op)] = value
    for op, method, step in [(PAUSE, 'manage.pause', 0), (FIRST, 'manage.step', 0)]:
        audit(op, method, 'queued')
        audit(op, method, 'applied', step)
        done = receipt(op, 'applied', step)
        operation(op, method, 'applied', step,
                  dict(step=step, receipt=done) if method == 'manage.step' else None, method == 'manage.step')
    audit(HOLD, 'manage.step', 'queued')
    operation(HOLD, 'manage.step', 'queued')
    rec['active_step'] = cid(HOLD)
    rec['pending'] = [cid(HOLD)]
    checkpoints = {'held': json.loads(json.dumps(rec))}
    operation(INBOX, 'hub.inbox', 'queued', req=inbox())
    rec['pending'].append(cid(INBOX))
    rec['messages']['ff'*16] = native.sha(native.wire.encode(inbox()['params']['message']))
    audit(INBOX, 'hub.inbox', 'queued')
    checkpoints['queued'] = json.loads(json.dumps(rec))
    rec['operations'][cid(INBOX)]['receipt'] = receipt(INBOX, 'cancelled')
    rec['pending'].remove(cid(INBOX))
    audit(INBOX, 'hub.inbox', 'cancelled')
    rec['cancellations'][cid(CANCEL)] = dict(request=cancel(), receipt=receipt(INBOX, 'cancelled'))
    checkpoints['cancelled'] = json.loads(json.dumps(rec))
    error = dict(code='unavailable', message='unavailable', retryable=False)
    failed = receipt(HOLD, 'failed', error=error)
    rec['operations'][cid(HOLD)]['receipt'] = failed
    rec['operations'][cid(HOLD)]['response'] = dict(step=1, receipt=failed)
    rec['active_step'] = None
    rec['pending'] = []
    audit(HOLD, 'manage.step', 'failed', 1)
    checkpoints['final'] = rec
    start = request(START, 'hub.start')
    managed = dict(running=True, paused=True, cancellation_pending=False, recovery_fault=None,
                   operations={cid(START): dict(intent=native.intent(start, HUB), scope=scope('hub.start'),
                                                receipt=receipt(START, 'applied', 0))},
                   recovery=dict(operation_id=cid(START), intent=native.intent(start, HUB), scope=scope('hub.start'),
                                 grant_generation=native.GRANT_GENERATION, delegation_generation=native.DELEGATION_GENERATION))
    return dict(target=TARGET, actor=ACTOR, hub=HUB, schedule=native.SCHEDULE,
                lifecycle_methods=METHODS, generation=native.PATCH_GENERATION,
                grant_generation=native.GRANT_GENERATION, delegation_generation=native.DELEGATION_GENERATION,
                code_files={p: raw.hex() for p, raw in code.items()},
                code_revision=base.module.code_tree({p: raw.hex() for p, raw in code.items()}),
                files=native.hexed(files), snapshot_hash=snapshot, manifest=m, wasm_sha256=native.sha(wasm),
                managed=managed, receiver=checkpoints, requests=dict(start=request(START, 'hub.start'), pause=request(PAUSE, 'manage.pause'), first=request(FIRST, 'manage.step'),
                hold=request(HOLD, 'manage.step'), inbox=inbox(), cancel=cancel()),
                journal=dict(version='1.0', trace_id=native.TRACE, coglet=TARGET, code_hash=native.sha(wasm),
                             manifest_hash=native.sha(native.wire.encode(m)), before_hash=snapshot, input_hash=snapshot,
                             output_hash=snapshot, budgets=m['budgets'], grants=[], boundary=[], calls=[], actions=[],
                             timers=[], llm_requests=[], logs=[], input_files=native.hexed(files), output_files=native.hexed(files)))


def generate():
    body = dict(name=CASE, peer_role='hub', fixtures=['hub2.'+CASE], timeout_ms=30000,
                description='Actual native WAMR unresolved step fences inbox application. Original-WAL checkpoints before healing prove queued custody, actor-isolated cancellation, exact retries and no inbox append; guest really completes before reopen. Raw trusted-local sender seam, not Kernel sender policy.',
                steps=schedules())
    base.dump(ROOT/'conformance/hub2'/f'{CASE}.json', body)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--wasm')
    args = parser.parse_args()
    if args.wasm:
        json.dump(expected(Path(args.wasm).read_bytes()), sys.stdout, sort_keys=True)
    else:
        generate()

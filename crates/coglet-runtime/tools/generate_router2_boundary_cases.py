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


def expected(wasm, case=CASE):
    m = manifest()
    if case == 'native-queue-backpressure':
        m['budgets']['wall_time_us'] = 8000000
        # WAMR's admitted compute range is <= i32::MAX. The pressure guest
        # does real bulk-memory work per charged opcode, not a cheap spin.
        m['budgets']['compute'] = 2000000000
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
    result = dict(target=TARGET, actor=ACTOR, hub=HUB, schedule=native.SCHEDULE,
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
    if case == 'native-queue-backpressure':
        pressure(result, files)
    return result


def pressure(result, files):
    """Original neutral admissions, not responses or production state."""
    rec = json.loads(json.dumps(result['receiver']['held']))
    admissions, hashes = [], [native.snapshot_tree(files)]
    raw = b''
    for i in range(255):
        op, mid = f'{0x1000+i:032x}', f'{0x2000+i:032x}'
        event = dict(source=ACTOR, kind='hub.note', seq=i, logical_time=0,
                     payload=dict(n=i), correlation_id=mid)
        req: dict[str, Any] = dict(method='hub.inbox', target=TARGET, correlation_id=op, timeout_ms=2000,
                   params=dict(message=dict(id=mid, sender=ACTOR, event=event), actor=ACTOR))
        queued = dict(operation_id=op, state='queued', step=None, error=None)
        saved = dict(response=None, intent=native.intent(req), request=req,
                     scope=dict(actor=ACTOR, method='hub.inbox'), receipt=queued)
        audit = dict(operation_id=op, actor=ACTOR, ticket=None, method='hub.inbox',
                     target=TARGET, step=0, before_hash=hashes[0], after_hash=hashes[0], outcome='queued')
        rec['operations'][op] = saved
        rec['pending'].append(op)
        rec['messages'][mid] = native.sha(native.wire.encode(req['params']['message']))
        rec['audit'].append(audit)
        line = json.dumps(dict(**req['params']['message'], index=i), ensure_ascii=False,
                          sort_keys=True, separators=(',', ':')).encode()+b'\n'
        raw += line
        hashes.append(native.snapshot_tree({**files, '/data/inbox.jsonl':raw}))
        admissions.append(dict(request=req, saved=saved, audit=audit, line=line.hex()))
    result['pressure'] = dict(admissions=admissions, hashes=hashes, full_receiver=rec)


def generate():
    body = dict(name=CASE, peer_role='hub', fixtures=['hub2.'+CASE], timeout_ms=30000,
                description='Actual native WAMR unresolved step fences inbox application. Original-WAL checkpoints before healing prove queued custody, actor-isolated cancellation, exact retries and no inbox append; guest really completes before reopen. Raw trusted-local sender seam, not Kernel sender policy.',
                steps=schedules())
    base.dump(ROOT/'conformance/hub2'/f'{CASE}.json', body)
    sender_case = 'sender-native-inbox-cancel'
    steps = schedules()
    # Foreign cancellation is checked as a typed local API denial by the peer;
    # it has no receiver frame and MUST NOT be synthesized into a wire error.
    steps = steps[:4] + steps[6:]
    base.dump(ROOT/'conformance/hub2'/f'{sender_case}.json', dict(
        name=sender_case, peer_role='hub', fixtures=['hub2.'+sender_case], timeout_ms=30000,
        description='Production client sender admits actual queued inbox and original-actor cancel on both listeners. '
        'A separately mapped/granted actor is locally denied. Original WAL independently proves cancellation, '
        'no materialized inbox, immutable original receipt across native completion and receiver reopen. '
        'Native hold/lifecycle setup are raw, not lifecycle sender proof.', steps=steps))
    pressure_case = 'native-queue-backpressure'
    body = dict(name=pressure_case, peer_role='hub', fixtures=['hub2.'+pressure_case], timeout_ms=60000,
                description='255 real QUIC inbox admissions plus an actual native WAMR step occupy all 256 mutation slots. Overflow returns retryable resource_exhausted without any WAL change; independent original-WAL custody and materialization checks before and after actual guest completion. Not sender relay or stream fairness qualification.',
                steps=[base.send(inbox()), native.error(INBOX, 'resource_exhausted')])
    base.dump(ROOT/'conformance/hub2'/f'{pressure_case}.json', body)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--wasm')
    parser.add_argument('--case', choices=[CASE, 'native-queue-backpressure'], default=CASE)
    args = parser.parse_args()
    if args.wasm:
        json.dump(expected(Path(args.wasm).read_bytes(), args.case), sys.stdout, sort_keys=True)
    else:
        generate()

#!/usr/bin/env python3
"""Neutral router2 native-lifecycle cases and independent durable expectations.

`generate()` writes the wasm-independent hub2 wire schedules. `expected(case, wasm)`
independently derives the whole durable state the actual native run must leave in the
ORIGINAL WAL for a given qualified coglet-counter artifact: Git-SHA-256 snapshot hashes,
receipt/audit ledgers, operation intents, seeds, event wakes, ordered `/logs` stream
bytes and committed journal fields. Qualified counter bytes are an external build
artifact, so nothing here is derived from an observed reply or from the Rust runtime.

The Rust peer runs `generate_router2_native_cases.py --expected CASE --wasm PATH` and
then checks the retired original WAL against that output. Fixture identities, grants and
budgets are fixed protocol/test inputs, not outputs of the implementation.
"""
from pathlib import Path
import argparse
import hashlib
import importlib.util
import json
import sys

ROOT = Path(__file__).resolve().parents[3]
_spec = importlib.util.spec_from_file_location(
    'router2_manage_inputs', Path(__file__).with_name('generate_router2_manage_cases.py'))
assert _spec is not None and _spec.loader is not None
base = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(base)
wire = base.wire

HUB, TARGET, ACTOR = base.HUB, base.TARGET, base.ACTOR
cid, ctx, send = base.cid, base.ctx, base.send
snapshot_tree, obj = base.snapshot_tree, base.obj

CASES = ('sender-native-observe-read-tail', 'sender-native-pause-step-receipt', 'native-pause-single-step', 'native-single-step-requires-pause', 'native-lifecycle-start-stop',
         'native-alias-pause-step-canonical-retry')
TRACE = '11' * 16
SCHEDULE = dict(trace_id=TRACE, seed=1, runtime_bytes=33554432, stack_bytes=65536)
LIFECYCLE_METHODS = ('manage.patch', 'hub.install', 'hub.receipt', 'hub.status', 'hub.start', 'hub.stop',
                     'manage.read', 'manage.pause', 'manage.step')
GRANT_GENERATION = 7
DELEGATION_GENERATION = 9
PATCH_GENERATION = 5
# Written from the guest's own source/manifest, not from the runtime under test.
COUNTER_MANIFEST = json.loads((ROOT / 'coglets/counter/manifest.json').read_text())


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def manifest():
    # Counter budgets and artifact; no adapter subscription in this manage-step fixture.
    return dict(COUNTER_MANIFEST, id=TARGET, subscriptions=[])


def code_files(wasm):
    record = dict(version='2.0', source_tree='ab' * 32, recipe_sha256='11' * 32, policy_sha256='22' * 32,
                  transform_sha256='33' * 32, original_sha256=sha(wasm), rewritten_sha256=sha(wasm))
    return {'bin/step.wasm': wasm, 'build/provenance.cbor': wire.encode(record),
            'manifest.json': json.dumps(manifest(), separators=(',', ':')).encode()}


def request(op, method, params=None, actor=ACTOR):
    return dict(correlation_id=cid(op), method=method, target=TARGET, params=params or {},
                context=ctx(actor), timeout_ms=2000)


def match(value, within=8000):
    return dict(match=value, within_ms=within)


def reply(op, **fields):
    return match({'correlation_id': cid(op), 'type': 'reply', **fields})


def error(op, code):
    return match({'correlation_id': cid(op), 'type': 'error', 'error.code': code})


def log_line(count):
    entry = dict(fields={}, level='info', message=f'count={count}')
    return (json.dumps(entry, sort_keys=True, separators=(',', ':')) + '\n').encode()


def read(op, path, text):
    raw = text.encode()
    return [send(request(op, 'manage.read', dict(path=path, offset=0, limit=4096))),
            reply(op, **{'result.text': text, 'result.next_offset': len(raw), 'result.eof': True})]


def status(op, state, step):
    return [send(request(op, 'hub.status')),
            reply(op, **{'result.state': state, 'result.pending': 0, 'result.step': step,
                         'result.generation': PATCH_GENERATION})]


def applied(op, step=None):
    fields = {'result.operation_id': cid(op), 'result.state': 'applied', 'result.error': None}
    if step is not None:
        fields['result.step'] = step
    return reply(op, **fields)


def stepped(op, step):
    return reply(op, **{'result.step': step, 'result.receipt.operation_id': cid(op),
                        'result.receipt.state': 'applied', 'result.receipt.step': step,
                        'result.receipt.error': None})


def counter_text(n):
    return str(n)


def log_text(n):
    return b''.join(log_line(i) for i in range(1, n + 1)).decode()


def schedules():
    out = {}
    start = request(0x10, 'hub.start')
    pause = request(0x12, 'manage.pause')
    step0, step1 = request(0x13, 'manage.step'), request(0x15, 'manage.step')
    out['native-pause-single-step'] = [
        send(start), applied(0x10, 0),
        send(pause), applied(0x12, 0),
        *status(0x11, 'paused', 0),
        send(step0), stepped(0x13, 0),
        *read(0x14, '/data/count', counter_text(1)),
        send(step1), stepped(0x15, 1),
        *status(0x16, 'paused', 1),
        *read(0x17, '/data/count', counter_text(2)),
        *read(0x18, '/logs/events.jsonl', log_text(2)),
        send(step1), stepped(0x15, 1),  # original-ID retry: same receipt, no third guest step
        *status(0x19, 'paused', 1),
        *read(0x1a, '/data/count', counter_text(2)),
    ]
    guard = request(0x22, 'manage.step')
    out['native-single-step-requires-pause'] = [
        send(request(0x20, 'hub.start')), applied(0x20, 0),
        send(guard), error(0x22, 'conflict'),
        *status(0x21, 'running', 0),
        send(request(0x23, 'manage.read', dict(path='/data/count', offset=0, limit=64))), error(0x23, 'not_found'),
        send(request(0x24, 'manage.pause')), applied(0x24, 0),
        send(request(0x25, 'manage.step')), stepped(0x25, 0),
        *read(0x26, '/data/count', counter_text(1)),
        *status(0x27, 'paused', 0),
    ]
    out['native-lifecycle-start-stop'] = [
        send(request(0x30, 'hub.start')), applied(0x30, 0),
        *status(0x31, 'running', 0),
        send(request(0x30, 'hub.start')), applied(0x30, 0),
        send(request(0x32, 'hub.stop')), applied(0x32, 0),
        *status(0x33, 'stopped', 0),
        send(request(0x32, 'hub.stop')), applied(0x32, 0),
        send(request(0x30, 'hub.start')), applied(0x30, 0),
        *status(0x34, 'stopped', 0),
    ]
    out['native-alias-pause-step-canonical-retry'] = [
        send(start), applied(0x10, 0),
        send(dict(pause, method='debug.pause')), applied(0x12, 0),
        send(pause), applied(0x12, 0),
        *status(0x11, 'paused', 0),
        send(dict(step0, method='debug.step')), stepped(0x13, 0),
        send(step0), stepped(0x13, 0),
        *read(0x14, '/data/count', counter_text(1)),
        *read(0x18, '/logs/events.jsonl', log_text(1)),
        *status(0x19, 'paused', 0),
    ]
    # Only pause/step/receipt are production sender operations here; lifecycle
    # setup and read/status controls remain explicitly raw, not relabelled proof.
    out['sender-native-pause-step-receipt'] = [
        send(start), applied(0x10, 0), send(pause), applied(0x12, 0),
        send(step0), stepped(0x13, 0),
        send(request(0x40, 'hub.receipt', dict(operation_id=cid(0x13)))),
        reply(0x40, **{'result.operation_id': cid(0x13), 'result.state': 'applied', 'result.step': 0,
                      'result.error': None}),
        *read(0x14, '/data/count', counter_text(1)),
        *read(0x18, '/logs/events.jsonl', log_text(1)), *status(0x19, 'paused', 0),
    ]
    device = '6e7a1cdd29b0b78fd13af4c5598feff4ef2a97166e3ca6f2e4fbfccd80505bf1'
    def local(op, method, fields):
        return dict(version='local-2', operation_id=cid(op), op=method, timeout_ms=2000,
                    params=dict(device=device, target=TARGET, **fields))
    local_read = local(0x41, 'manage.read', dict(read=dict(path='/data/count', offset=0, limit=64)))
    local_tail = local(0x42, 'manage.tail_log', dict(tail=dict(from_offset=0)))
    denied_read = local(0x43, 'manage.read', dict(read=dict(path='/data/private', offset=0, limit=64)))
    tail_bytes = (json.dumps(dict(file_offset=0, hex=log_line(1).hex(), path='/logs/events.jsonl'),
                             sort_keys=True, separators=(',', ':')) + '\n').encode()
    def local_match(op, method, **fields):
        return match(dict(version='local-2', operation_id=cid(op), op=method, **fields))
    out['sender-native-observe-read-tail'] = [
        send(start), applied(0x10, 0), send(pause), applied(0x12, 0), send(step0), stepped(0x13, 0),
        send(local_read), local_match(0x41, 'manage.read', **{'receipt.state':'applied', 'error':None,
            'result.text':'1', 'result.next_offset':1, 'result.eof':True, 'result.step':0}),
        send(local_tail), local_match(0x42, 'manage.tail_log', **{'receipt.state':'applied', 'error':None,
            'result.hex':tail_bytes.hex(), 'result.next_offset':len(tail_bytes)}),
        send(denied_read), local_match(0x43, 'manage.read', **{'error.code':'permission_denied', 'result':None}),
        *status(0x19, 'paused', 0),
    ]
    return out


DESCRIPTIONS = {
    'sender-native-observe-read-tail': (
        'Real local-2 production observation Service uses the selected enrolled Session on each listener '
        'to read actual native counter data and tail actual ordered log bytes. Exact path denial has '
        'no receiver callback; all local operations preserve original WAL. Native lifecycle is raw setup.'),
    'sender-native-pause-step-receipt': (
        'Production Service::send_client pause, step and original-ID receipt reach real DeviceHandler '
        'and native WAMR counter. Retired original WAL proves one canonical step/receipt/audit/count/log. '
        'Raw start/read/status remain setup/independent controls, not lifecycle/observation sender proof.'),
    'native-alias-pause-step-canonical-retry': (
        'At responder Session cutoff-1 debug.pause/debug.step use canonical-only grants and retain canonical '
        'original intents/receipts/audit/wake. Same-ID manage retries are WAL-read-only, return exact original '
        'replies and execute no second native counter step. Synthetic build provenance, not publication proof.'),
    'native-pause-single-step': (
        'Actual hub.start/manage.pause/manage.step execute the qualified coglet-counter through native WAMR twice; '
        'exact retry returns the original receipt without a third guest step. Independent original-WAL oracle checks '
        'count/log bytes, journal, receipts and audit. Trusted-local raw sender seam, not Kernel sender policy.'),
    'native-single-step-requires-pause': (
        'manage.step on a running unpaused coglet is conflict with no guest entry, ledger row or /data/count; '
        'after manage.pause the same method executes native guest step 0. Paired positive control.'),
    'native-lifecycle-start-stop': (
        'Actual hub.start loads the qualified native guest, status is running, retry returns the original receipt, '
        'hub.stop stops it; no guest step is entered. Durable lifecycle receipts and recovery authority are checked.'),
}


def generate():
    for name, steps in schedules().items():
        body = dict(name=name, peer_role='hub', fixtures=['hub2.' + name], description=DESCRIPTIONS[name],
                    timeout_ms=30000, steps=steps)
        base.dump(ROOT / 'conformance/hub2' / f'{name}.json', body)


# ---------------------------------------------------------------- expectations


def seed_for(step):
    """Runtime step seed: first 8 bytes of SHA-256(CBOR([schedule seed, step]))."""
    return int(sha(wire.encode([SCHEDULE['seed'], step]))[:16], 16)


def intent(req, peer=None):
    value = {k: req.get(k) for k in ('method', 'target', 'params', 'context')}
    if peer is not None:
        value['peer'] = peer
    return sha(wire.encode(value))


def hexed(files):
    return {p: raw.hex() for p, raw in sorted(files.items())}


def receipt(op_id, state, step):
    return dict(operation_id=op_id, state=state, step=step, error=None)


def expected(case, wasm):
    """Whole independent durable expectation for one case and counter artifact."""
    code = code_files(wasm)
    code_abs = {'/code/' + p: raw for p, raw in code.items()}
    h_code = base.module.code_tree({p: raw.hex() for p, raw in code.items()})
    scope = lambda method: dict(actor=ACTOR, method=method)
    # files[n]: runtime files after n committed counter steps (each adds exactly one event).
    files = [dict(code_abs)]
    for n in range(1, 4):
        files.append({**files[0], '/data/count': counter_text(n).encode(),
                      '/logs/events.jsonl': b''.join(log_line(i) for i in range(1, n + 1))})
    tree = lambda n: snapshot_tree(files[n])
    managed_ops, receiver_ops, audit, records, log_stream = {}, {}, [], [], []
    committed, running, paused, recovery, seen = 0, False, False, None, {}
    conflicts, reads = [], {}
    for item in schedules()[case]:
        req = item.get('send')
        if req is None:
            continue
        if req.get('version') == 'local-2':
            continue  # read-only observations leave no DeviceHandler operation or WAL changes
        req = dict(req, method={'debug.pause': 'manage.pause', 'debug.step': 'manage.step'}.get(
            req['method'], req['method']))
        op, method = req['correlation_id'], req['method']
        if op in seen:
            if seen[op] != req:
                raise ValueError('retry must be the identical original request')
            continue  # exact retry has no durable effect
        seen[op] = req
        last = max(committed - 1, 0)  # managed status/receipt step and receiver last_step
        if method == 'manage.read' and committed:
            reads[op] = dict(step=last, snapshot_hash=tree(committed))
        if method in ('hub.start', 'hub.stop'):
            managed_ops[op] = dict(intent=intent(req, HUB), receipt=receipt(op, 'applied', last),
                                   scope=scope(method))
            running, paused = method == 'hub.start', False
            if method == 'hub.start':
                recovery = dict(operation_id=op, intent=intent(req, HUB), scope=scope(method),
                                grant_generation=GRANT_GENERATION, delegation_generation=DELEGATION_GENERATION)
        elif method == 'manage.pause':
            if not running:
                raise ValueError('pause schedule needs a running coglet')
            paused = True
            h = tree(committed)
            for outcome in ('queued', 'applied'):
                audit.append(dict(operation_id=op, actor=ACTOR, ticket=None, method=method, target=TARGET,
                                  step=last, before_hash=h, after_hash=h, outcome=outcome))
            receiver_ops[op] = dict(request=req, intent=intent(req), scope=scope(method),
                                    receipt=receipt(op, 'applied', last), response=None)
        elif method == 'manage.step':
            if not paused:
                conflicts.append(op)  # rejected before admission: no ledger row, audit or wake
                continue
            k = committed
            before, after = tree(k), tree(k + 1)
            audit.append(dict(operation_id=op, actor=ACTOR, ticket=None, method=method, target=TARGET,
                              step=last, before_hash=before, after_hash=before, outcome='queued'))
            audit.append(dict(operation_id=op, actor=ACTOR, ticket=None, method=method, target=TARGET,
                              step=k, before_hash=before, after_hash=after, outcome='applied'))
            done = receipt(op, 'applied', k)
            receiver_ops[op] = dict(request=req, intent=intent(req), scope=scope(method), receipt=done,
                                    response=dict(step=k, receipt=done), completed_trace=TRACE)
            offset = sum(len(log_line(i)) for i in range(1, k + 1))
            log_stream.append(json.dumps(dict(file_offset=offset, hex=log_line(k + 1).hex(),
                                              path='/logs/events.jsonl'), sort_keys=True,
                                         separators=(',', ':')) + '\n')
            records.append(dict(
                version='1.0', trace_id=TRACE, coglet=TARGET, step=k, seed=seed_for(k), code_hash=sha(wasm),
                manifest_hash=sha(wire.encode(manifest())), before_hash=before, input_hash=before, output_hash=after,
                policy=manifest()['budgets']['compute_mode'], budgets=manifest()['budgets'], grants=[], boundary=[],
                event=dict(source=TARGET, kind='runtime.manage_step', seq=k, payload={}, correlation_id=op),
                calls=[dict(op='log', argument=dict(fields={}, level='info', message=f'count={k + 1}'), result=0)],
                actions=[], timers=[], llm_requests=[],
                logs=[dict(fields={}, level='info', message=f'count={k + 1}')],
                input_files=hexed(files[k]), output_files=hexed(files[k + 1]), status='committed'))
            committed += 1
    return dict(
        target=TARGET, actor=ACTOR, hub=HUB, code_revision=h_code,
        code_files={p: raw.hex() for p, raw in sorted(code.items())},
        schedule=SCHEDULE, lifecycle_methods=list(LIFECYCLE_METHODS) + (["manage.tail_log"] if case == "sender-native-observe-read-tail" else []), generation=PATCH_GENERATION,
        grant_generation=GRANT_GENERATION, delegation_generation=DELEGATION_GENERATION,
        wasm_sha256=sha(wasm), conflicts=conflicts, reads=reads,
        managed=dict(running=running, paused=paused, operations=managed_ops, recovery=recovery),
        install_files=hexed(files[0]), files=hexed(files[committed]), snapshot_hash=tree(committed),
        steps=committed, log_stream=''.join(log_stream), records=records,
        receiver=dict(active_step=None, retired_wakes=[], cancellations={}, rejected_actions={},
                      operations=receiver_ops, pending=[], messages={}, audit=audit))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--expected')
    parser.add_argument('--wasm')
    args = parser.parse_args()
    if args.expected:
        if args.expected not in CASES or not args.wasm:
            parser.error('--expected needs a native case and --wasm')
        json.dump(expected(args.expected, Path(args.wasm).read_bytes()), sys.stdout, sort_keys=True)
        return
    generate()


if __name__ == '__main__':
    main()

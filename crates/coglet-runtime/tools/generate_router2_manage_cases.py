#!/usr/bin/env python3
"""Reproduce router2 manage.read/manage.write/hub.status cases and expected state.

Everything here is neutral Python: the minimal ABI wasm and CBOR provenance come
from the preinstall conformance helper, and the Git SHA-256 snapshot tree hash is
recomputed below over every /code, /data and /logs file. The Rust peer checks its
own code-tree hash against this and compares reopened WAL files, receipts, audit
and staged changes to the expected maps. Synthetic trusted-local staging/state
producer only: not native guest execution, git-push-activate or daemon restart.
"""
from pathlib import Path
import hashlib
import importlib.util
import json
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
SOURCE = ROOT  # frozen historical input root; tests redirect only generated outputs
TOOLS = ROOT / 'crates/coglet-runtime/tools/manage-preinstall-conformance.py'
spec = importlib.util.spec_from_file_location('preinstall_inputs', TOOLS)
assert spec is not None and spec.loader is not None
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
wire = module.wire

HUB = '8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394'
TARGET = 'coglet:ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1'
FOREIGN = 'hub:ca93ac1705187071d67b83c7ff0efe8108e8ec4530575d7726879333dbdabe7c'
ACTOR = 'hub:' + HUB
T66, T77, T88 = '66' * 16, '77' * 16, '88' * 16
TAA, TBB = 'aa' * 16, 'bb' * 16
DATA = '/data/test.txt'
NOTE = '/data/notes/note.txt'  # hub-write-path admits only [a-zA-Z0-9_./-]
NOTE_TEXT = 'héllo\n"quoted" \\ backslash'
STALE = 'ee' * 32
STEP = 0  # exactly one synthetic committed producer step


def obj(kind, raw):
    return hashlib.sha256(kind.encode() + b' ' + str(len(raw)).encode() + b'\0' + raw).digest()


def snapshot_tree(files):
    """ABI snapshot hash: Git SHA-256 tree over /code, /data and /logs files."""
    root = {}
    for path, raw in files.items():
        parts = path[1:].split('/')
        node = root
        for part in parts[:-1]:
            node = node.setdefault(part, {})
        node[parts[-1]] = raw

    def tree(node):
        entries = []
        for name, child in node.items():
            is_dir = isinstance(child, dict)
            digest = tree(child) if is_dir else obj('blob', child)
            mode = b'40000' if is_dir else b'100644'
            entries.append((name.encode() + (b'/' if is_dir else b''), mode + b' ' + name.encode() + b'\0' + digest))
        return obj('tree', b''.join(value for _, value in sorted(entries)))
    return tree(root).hex()


def code_files():
    mod = module.wasm()
    record = dict(version='2.0', source_tree='aa' * 32, recipe_sha256='bb' * 32, policy_sha256='cc' * 32,
                  transform_sha256='dd' * 32, original_sha256=hashlib.sha256(mod).hexdigest(),
                  rewritten_sha256=hashlib.sha256(mod).hexdigest())
    manifest = dict(version='1.0', id=TARGET, subscriptions=[], required_capabilities=[], exclusive_outputs=[],
                    budgets=dict(compute=10000, compute_mode='fixture.interpreter', memory_pages=2,
                                 wall_time_us=2000000, max_events=16, host_bytes=65536))
    return {'bin/step.wasm': mod, 'build/provenance.cbor': wire.encode(record),
            'manifest.json': json.dumps(manifest, separators=(',', ':')).encode()}


def cid(n):
    return f'{n:02x}' * 16


def ctx(actor, ticket=None):
    return dict(actor=actor, **({'ticket': ticket} if ticket else {}))


def read(op, actor, ticket=None, path=DATA, offset=0, limit=64):
    return dict(correlation_id=cid(op), method='manage.read', target=TARGET,
                params=dict(path=path, offset=offset, limit=limit), context=ctx(actor, ticket), timeout_ms=2000)


def status(op, actor, ticket=None):
    return dict(correlation_id=cid(op), method='hub.status', target=TARGET, params={},
                context=ctx(actor, ticket), timeout_ms=2000)


def write(op, path, text, expected_hash, actor=ACTOR, ticket=None):
    # manage.write carries actor/ticket in params, never in request context.
    return dict(correlation_id=cid(op), method='manage.write', target=TARGET,
                params=dict(path=path, text=text, expected_hash=expected_hash, **ctx(actor, ticket)),
                timeout_ms=2000)


def error(op, code):
    return {'correlation_id': cid(op), 'type': 'error', 'error.code': code}


def method_refusal(op):
    return dict(match=dict(type='error', correlation_id=cid(op), **{
        'error.code': 'invalid_argument', 'error.message': 'invalid_argument',
        'error.retryable': False}), within_ms=2000)


def receipt(op, state, step=None, code=None):
    return {'operation_id': cid(op), 'state': state, 'step': step, 'error': code}


def send(value):
    return dict(send=value)


def match(value):
    return dict(match=value, within_ms=8000)


def dump(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + '\n')


def generate():
    code = code_files()
    base = {'/code/' + p: raw for p, raw in code.items()}
    h_code = module.code_tree({p: raw.hex() for p, raw in code.items()})
    s0 = {**base, DATA: b'original'}
    h0 = snapshot_tree(s0)
    s1 = {**s0, NOTE: NOTE_TEXT.encode()}
    h1 = snapshot_tree(s1)
    hexed = lambda files: {p: raw.hex() for p, raw in sorted(files.items())}
    scope = lambda actor, method: dict(actor=actor, ticket=None, method=method)

    def state(files, operations=None, audit=None, changes=None) -> dict[str, Any]:
        return dict(files=hexed(files), hash=snapshot_tree(files), operations=operations or {},
                    audit=audit or [], changes=changes or [], pending=[])

    def read_ok(op, actor, ticket, text='original', path=DATA, h=h0):
        return [send(read(op, actor, ticket, path=path)),
                match({'correlation_id': cid(op), 'type': 'reply', 'result.text': text,
                       'result.snapshot_hash': h, 'result.next_offset': len(text.encode()),
                       'result.eof': True, 'result.step': STEP})]

    def status_ok(op, actor, ticket):
        return [send(status(op, actor, ticket)),
                match({'correlation_id': cid(op), 'type': 'reply', 'result.state': 'stopped',
                       'result.pending': 0, 'result.step': STEP,
                       'result.generation': 5, 'result.live_tree': h_code})]

    def audit(op, outcome, before, after, actor=ACTOR):
        return dict(operation_id=cid(op), actor=actor, ticket=None, method='manage.write', target=TARGET,
                    step=STEP, before_hash=before, after_hash=after, outcome=outcome)

    applied_ops = {cid(60): dict(receipt=receipt(60, 'applied', STEP), scope=scope(ACTOR, 'manage.write'),
                                 params=write(60, NOTE, NOTE_TEXT, h0)['params'])}
    applied_audit = [audit(60, 'queued', h0, h0), audit(60, 'applied', h0, h1)]
    applied_changes = [dict(actor=ACTOR, ticket=None, target=TARGET, audit_id=cid(60), method='manage.write',
                            path=NOTE, before=None, after=NOTE_TEXT.encode().hex())]
    applied = state(s1, applied_ops, applied_audit, applied_changes)
    baseline = state(s0)
    quiescent_read = lambda op: read_ok(op, ACTOR, None)

    cases = {}

    def add(name, description, steps, expected):
        cases[name] = (dict(name=name, peer_role='hub', fixtures=['hub2.' + name], description=description,
                            timeout_ms=20000, steps=steps), expected)

    add('manage-read-scoped-allowed',
        'Scoped coglet actor+ticket reads committed /data through current manage.read; hash is Python-computed.',
        read_ok(40, TARGET, T66), baseline)
    add('manage-read-actor-isolation', 'A ticket granted to another actor is permission_denied before disclosure.',
        [send(read(41, TARGET, T77)), match(error(41, 'permission_denied'))] + quiescent_read(52), baseline)
    add('manage-read-ended-ticket', 'A provisioned then ended ticket is permission_denied before disclosure.',
        [send(read(42, TARGET, T88)), match(error(42, 'permission_denied'))] + quiescent_read(53), baseline)
    add('manage-read-expired-scope',
        'A genuinely provisioned scope whose own expiry equals the authority time is permission_denied; unchanged state, actor read still works.',
        [send(read(61, TARGET, TAA)), match(error(61, 'permission_denied'))] + quiescent_read(62), baseline)
    add('manage-read-stale-generation-scope',
        'A genuinely provisioned scope at a stale grant generation is permission_denied; unchanged state, actor read still works.',
        [send(read(63, TARGET, TBB)), match(error(63, 'permission_denied'))] + quiescent_read(64), baseline)
    add('manage-read-revoked-grant',
        'After a durable higher-generation tombstone of manage.read, a previously valid scoped ticket is permission_denied on the live link; unrevoked hub.status still works.',
        [send(read(65, TARGET, T66)), match(error(65, 'permission_denied'))] + status_ok(66, ACTOR, None), baseline)
    add('manage-read-revoked-delegation',
        'After the installed delegation is durably revoked, a previously valid scoped manage.read AND the legitimate actor hub.status are permission_denied on the live link (the same fixture without revocation passes in manage-read-scoped-allowed / manage-status-scoped-allowed); unchanged state.',
        [send(read(67, TARGET, T66)), match(error(67, 'permission_denied'))] + [send(status(68, ACTOR, None)), match(error(68, 'permission_denied'))], baseline)
    # Independent peer grants, signed delegation and the handler's trusted clock.
    # Peer scope/delegation clocks stay live in the exact-peer expiry case.
    for index, suffix in enumerate(('peer-grant-expired', 'peer-grant-generation',
                                    'delegation-expired', 'delegation-generation',
                                    'delegation-missing-method', 'clock-unavailable')):
        op = 100 + index
        steps = [send(read(op, ACTOR)), match(error(op, 'permission_denied'))]
        if suffix in ('peer-grant-expired', 'peer-grant-generation', 'delegation-missing-method'):
            steps += status_ok(110 + index, ACTOR, None)
        add('authority-' + suffix,
            'Actual receiver authority intersection; single independent trusted-local layer changed after valid signed install; no WAL/SQL effect.',
            steps, state(s0))

    # Raw install proof validation selects the TARGET key, never a caller signer.
    # These are Session envelope-signature refusals, not runtime grant denials.
    import subprocess
    import tempfile
    with tempfile.TemporaryDirectory(prefix='router2-delegation-') as directory:
        directory = Path(directory)
        def public(seed):
            key = directory / 'key.der'
            key.write_bytes(bytes.fromhex('302e020100300506032b657004220420') + bytes([seed]) * 32)
            return subprocess.run(['openssl', 'pkey', '-inform', 'DER', '-in', str(key), '-pubout', '-outform', 'DER'], check=True, capture_output=True).stdout[12:].hex()
        device = public(5)
        statement = dict(purpose='delegation', hub=HUB, device=device, coglet=TARGET,
                         generation=9, expires=1800001000,
                         methods=['manage.patch', 'hub.install', 'hub.receipt', 'hub.status',
                                  'manage.read', 'manage.write', 'hub.inbox', 'manage.pause', 'manage.step'])
        for index, (suffix, seed) in enumerate((('foreign-signer', 4), ('router-signer', 2), ('invalid-signature', 3))):
            signer = public(seed)
            preimage = directory / 'preimage'
            preimage.write_bytes(b'coglet/hub/0:delegation\n' + wire.encode(statement))
            signature = subprocess.run(['openssl', 'pkeyutl', '-sign', '-rawin', '-inkey', str(directory / 'key.der'), '-keyform', 'DER', '-in', str(preimage)], check=True, capture_output=True).stdout.hex()
            if suffix == 'invalid-signature':
                signature = '00' * 64
            proof = dict(statement=statement, signer=signer, signature=signature)
            op = 120 + index
            request = dict(correlation_id=cid(op), method='hub.install', target=TARGET,
                           params=dict(initial=h_code, delegation=proof), context=ctx(ACTOR), timeout_ms=2000)
            add('authority-delegation-' + suffix,
                'Raw signed install proof with correct bindings but unauthorized signer or corrupt signature; valid target-signed setup and same-link read control.',
                [send(request), method_refusal(op)] + quiescent_read(125 + index), state(s0))

    add('manage-read-missing-ticket', 'Omitting the ticket selects only absent non-ticket authority.',
        [send(read(43, TARGET)), match(error(43, 'permission_denied'))] + quiescent_read(54), baseline)
    add('manage-read-grant-is-not-write',
        'Read/status authority never implies manage.write; denial leaves state unchanged and the read still works.',
        [send(write(44, NOTE, 'intervention', h0, actor=FOREIGN)), match(error(44, 'permission_denied'))]
        + read_ok(45, FOREIGN, None), baseline)
    add('manage-write-stale-snapshot',
        'Wrong expected_hash is atomic conflict: no ledger/audit row and original data remains.',
        [send(write(46, NOTE, 'intervention', STALE)), match(error(46, 'conflict'))] + read_ok(47, TARGET, T66),
        baseline)
    add('manage-status-scoped-allowed', 'Scoped hub.status on the installed stopped coglet.',
        status_ok(48, TARGET, T66), baseline)
    add('manage-status-actor-isolation', 'Another actor ticket cannot disclose status.',
        [send(status(49, TARGET, T77)), match(error(49, 'permission_denied'))] + status_ok(55, ACTOR, None),
        baseline)
    add('manage-status-ended-ticket', 'Ended ticket cannot disclose status.',
        [send(status(50, TARGET, T88)), match(error(50, 'permission_denied'))] + status_ok(56, ACTOR, None),
        baseline)
    add('manage-status-missing-ticket', 'Missing ticket cannot disclose status.',
        [send(status(51, TARGET)), match(error(51, 'permission_denied'))] + status_ok(57, ACTOR, None), baseline)
    write_req = write(60, NOTE, NOTE_TEXT, h0)
    changed = lambda op: read_ok(op, ACTOR, None, text=NOTE_TEXT, path=NOTE, h=h1)
    applied_match = match({'correlation_id': cid(60), 'type': 'reply', 'result.operation_id': cid(60),
                           'result.state': 'applied', 'result.step': STEP, 'result.error': None})
    add('manage-write-applied-retry',
        'Correct expected_hash applies exactly once; exact retry is idempotent, changed intent conflicts.',
        [send(write_req), applied_match] + changed(61)
        + [send(write_req), applied_match,
           send(write(60, NOTE, 'changed intent', h0)), match(error(60, 'conflict'))] + changed(62), applied)
    outside = '/data/outside.txt'
    add('manage-write-path-limits',
        'Pinned write path denies out-of-scope, traversal and empty-component paths despite a correct expected_hash.',
        [send(write(63, outside, 'x', h0)), match(error(63, 'permission_denied')),
         send(write(64, '/data/notes/../outside.txt', 'x', h0)), match(error(64, 'permission_denied')),
         send(write(65, '/data/notes//empty.txt', 'x', h0)), match(error(65, 'permission_denied'))]
        + read_ok(66, ACTOR, None), baseline)
    add('manage-write-inbox-protected',
        'Full /data write scope still cannot replace the runtime-owned inbox or runtime namespace.',
        [send(write(68, '/data/inbox.jsonl', 'forged inbox', h0)), match(error(68, 'permission_denied')),
         send(write(69, '/data/runtime/cursor', 'forged cursor', h0)), match(error(69, 'permission_denied'))]
        + read_ok(70, ACTOR, None) + [send(write_req), applied_match] + changed(75), applied)
    add('manage-write-traversal',
        'Full /data write scope still denies dot, parent and empty components before any mutation.',
        [send(write(71, '/data/../data/test.txt', 'forged', h0)), match(error(71, 'permission_denied')),
         send(write(72, '/data/./test.txt', 'forged', h0)), match(error(72, 'permission_denied')),
         send(write(73, '/data//test.txt', 'forged', h0)), match(error(73, 'permission_denied'))]
        + read_ok(74, ACTOR, None) + [send(write_req), applied_match] + changed(76), applied)
    add('manage-write-wal-reopen',
        'Applied write survives handler/SQL/WAL reopen; original receipt/audit/hash remain after retry.',
        [send(write_req), applied_match, send(read(67, ACTOR, None, path=NOTE)),
         match({'correlation_id': cid(67), 'type': 'reply', 'result.text': NOTE_TEXT, 'result.snapshot_hash': h1}),
         send(write_req), applied_match], applied)

    # Runtime-owned inbox bytes are independently serialized, not read from replies.
    message: dict[str, Any] = dict(id='ff' * 16, sender=ACTOR,
                   event=dict(source=ACTOR, kind='hub.note', seq=0, logical_time=0,
                              payload=dict(text='hello\nworld λ'), correlation_id='ff' * 16))
    def inbox(op, msg=message):
        return dict(correlation_id=cid(op), method='hub.inbox', target=TARGET,
                    params=dict(message=msg, actor=ACTOR), timeout_ms=2000)
    line = json.dumps(dict(message, index=0), sort_keys=True, ensure_ascii=False, separators=(',', ':')) + '\n'
    inbox_files = {**s0, '/data/inbox.jsonl': line.encode()}
    inbox_hash = snapshot_tree(inbox_files)
    inbox_ops = {cid(80): dict(receipt=receipt(80, 'applied', STEP), scope=scope(ACTOR, 'hub.inbox'), params=inbox(80)['params'])}
    inbox_audit = [dict(audit(80, 'queued', h0, h0), method='hub.inbox'),
                   dict(audit(80, 'applied', h0, inbox_hash), method='hub.inbox')]
    inbox_change = dict(actor=ACTOR, ticket=None, target=TARGET, audit_id=cid(80), method='hub.inbox',
                        path='/data/inbox.jsonl', before=None, after=line.encode().hex())
    delivered = state(inbox_files, inbox_ops, inbox_audit, [inbox_change])
    delivered['messages'] = {message['id']: hashlib.sha256(wire.encode(message)).hexdigest()}
    # The synthetic producer event comes from TARGET at seq=0. The committed
    # execution reserves max(own-event seq + 1), so inbox wake starts at seq=1.
    delivered['router_queue'] = [[1, dict(source=TARGET, kind='runtime.inbox', seq=1, logical_time=1800000000000000,
                                         payload=dict(index=0, id=message['id']), correlation_id=message['event']['correlation_id'])]]
    delivered['router_next_ordinal'] = 2
    inbox_applied = match({'correlation_id': cid(80), 'type': 'reply', 'result': receipt(80, 'applied', STEP)})
    read_inbox = [send(read(81, ACTOR, path='/data/inbox.jsonl', limit=4096)),
                  match({'correlation_id': cid(81), 'type': 'reply', 'result.text': line,
                         'result.snapshot_hash': inbox_hash, 'result.eof': True})]
    add('manage-inbox-durable-dedup',
        'Inbox exact retry after handler/authority/WAL reopen preserves one original message, wake and immutable receipt.',
        [send(inbox(80)), inbox_applied, send(inbox(80)), inbox_applied] + read_inbox, delivered)
    changed_message = dict(message, event=dict(message['event'], payload=dict(text='changed')))
    add('manage-inbox-conflicting-id',
        'Changed intent under an admitted operation or message ID conflicts; exactly one original message and wake remain.',
        [send(inbox(80)), inbox_applied, send(inbox(80, changed_message)), match(error(80, 'conflict')),
         send(inbox(82, changed_message)), match(error(82, 'conflict'))] + read_inbox, delivered)

    step_request = dict(correlation_id=cid(90), method='manage.step', target=TARGET, params={},
                        context=ctx(ACTOR), timeout_ms=2000)
    guard_state = state(s0)
    guard_state['managed_flags'] = dict(running=True, paused=False)
    add('manage-step-requires-pause',
        'Actual granted manage.step conflicts on installed running/unpaused runtime; no new operation, wake or step. '
        'Running state is a trusted-local prerequisite, not native guest execution or hub.start qualification.',
        [send(step_request), match(error(90, 'conflict')),
         send(status(91, ACTOR)), match({'correlation_id': cid(91), 'type': 'reply',
              'result.state': 'running', 'result.pending': 0, 'result.step': STEP,
              'result.generation': 5, 'result.live_tree': h_code})], guard_state)

    # Runtime-facing raw-wire alias/retired-name qualification. Debug names are
    # temporary dated aliases, not permission to negotiate an old protocol.
    alias_read = read_ok(100, ACTOR, None)
    alias_read[0]['send']['method'] = 'debug.read'
    add('runtime-alias-read-before-cutoff',
        'Responder Session trusted clock is exactly cutoff-1; canonical read grant admits debug.read with unchanged original WAL/SQL.',
        alias_read + quiescent_read(101), baseline)
    alias_write = dict(write_req, method='debug.write')
    add('runtime-alias-write-canonical-retry',
        'At cutoff-1 debug.write is admitted under canonical grant; same-ID manage.write retry preserves canonical original intent/receipt/audit exactly once.',
        [send(alias_write), applied_match, send(write_req), applied_match] + changed(102), applied)
    # Before-cutoff normalization is not authorization. Keep an authorized
    # canonical read on the same link after every negative, and retain the exact
    # baseline receiver/WAL. Tickets are genuinely provisioned (or ended), not
    # syntactically invalid stand-ins for an authority decision.
    scoped_alias_read = read_ok(107, TARGET, T66)
    scoped_alias_read[0]['send']['method'] = 'debug.read'
    add('runtime-alias-read-scoped-allowed',
        'At cutoff-1 a real actor+ticket canonical read grant admits the alias without changing WAL/SQL.',
        scoped_alias_read + quiescent_read(108), baseline)
    for suffix in ('read', 'write', 'pause', 'step'):
        for authority_case, actor, ticket in (
                ('actor-isolation', TARGET, T77),
                ('ended-ticket', TARGET, T88),
                ('missing-ticket', TARGET, None),
                ('read-only-actor', FOREIGN, None)):
            # A read-only actor is an authorized read positive, not a denial.
            if suffix == 'read' and authority_case == 'read-only-actor':
                continue
            if suffix == 'write':
                raw = write(109, NOTE, 'must not apply', h0, actor, ticket)
            else:
                raw = read(109, actor, ticket) if suffix == 'read' else dict(
                    correlation_id=cid(109), method='manage.' + suffix, target=TARGET,
                    params={}, context=ctx(actor, ticket), timeout_ms=2000)
            raw['method'] = 'debug.' + suffix
            add(f'runtime-alias-{suffix}-{authority_case}',
                'At cutoff-1 alias normalization cannot add canonical actor/ticket/method authority; '
                'exact permission_denied, unchanged original WAL/all SQL, then canonical same-link read.',
                [send(raw), match(error(109, 'permission_denied')),
                 send(dict(raw, method='manage.' + suffix)), match(error(109, 'permission_denied'))]
                + quiescent_read(110), baseline)
    for clock in ('cutoff', 'missing-clock'):
        for suffix, params, context in (
                ('read', read(103, ACTOR)['params'], ctx(ACTOR)),
                ('write', write(103, NOTE, 'forged', h0)['params'], None),
                ('pause', {}, ctx(ACTOR)), ('step', {}, ctx(ACTOR))):
            raw = dict(correlation_id=cid(103), method='debug.' + suffix,
                       target=TARGET, params=params, timeout_ms=2000)
            if context is not None:
                raw['context'] = context
            add(f'runtime-alias-{suffix}-{clock}',
                'Actual raw QUIC request requires correlated nonretryable invalid_argument for removed method or expired/unverifiable debug alias; original durable state unchanged, same-link canonical control follows. No dispatch or adapter normalization.',
                quiescent_read(104) + [send(raw), method_refusal(103)], baseline)
    for suffix, original in (('push', 'git-push-activate'), ('fetch', 'fetch-scoped-allowed'), ('refs', None)):
        if original:
            historical = json.loads((SOURCE / f'conformance/fixtures/hub0/conformance/{original}.json').read_text())
            raw = next(s['send'] for s in historical['steps']
                       if s.get('send', {}).get('method') == 'hub.git.' + suffix).copy()
        else:
            raw = dict(method='hub.git.refs', target=TARGET, params={}, context=ctx(ACTOR), timeout_ms=2000)
        raw['correlation_id'] = cid(105)
        add('runtime-removed-git-' + suffix,
            'Actual raw QUIC request requires correlated nonretryable invalid_argument for removed method or expired/unverifiable debug alias; original durable state unchanged, same-link canonical control follows. No dispatch or adapter normalization.',
            quiescent_read(106) + [send(raw), method_refusal(105)], baseline)

    # The mutation and receipt frames use the actual production client sender;
    # read frames remain explicitly raw independent controls, not read sender proof.
    import copy
    for name, op, request, reply, controls, want in (
        ('sender-write-receipt-retry', 60, write_req, applied_match, changed(61), applied),
        ('sender-inbox-receipt-retry', 80, inbox(80), inbox_applied, read_inbox, delivered),
    ):
        poll = dict(correlation_id=cid(92), method='hub.receipt', target=TARGET,
                    params=dict(operation_id=cid(op)), context=ctx(ACTOR), timeout_ms=2000)
        poll_reply: dict[str, Any] = copy.deepcopy(reply)
        poll_reply['match']['correlation_id'] = cid(92)
        add(name, 'Production Service client mutation/receipt/retry reaches actual DeviceHandler; '
            'typed sender denials independently require no callback, unchanged WAL and all-table SQL. '
            'Read controls are raw; synthetic installed state is not native or full all-method proof.',
            [send(request), reply, send(poll), poll_reply, send(request), reply] + controls,
            copy.deepcopy(want))

    for kind, op in [('write', 60), ('inbox', 80)]:
        source_body, source_state = cases[f'sender-{kind}-receipt-retry']
        body, want = copy.deepcopy(source_body), copy.deepcopy(source_state)
        name = f'sender-ticketed-{kind}-receipt'
        body.update(name=name, fixtures=['hub2.' + name], description=body['description'] +
                    ' Explicit hub client actor and ticket remain unchanged at sender/receiver, never borrowed router scope.')
        for step in body['steps']:
            req = step.get('send')
            if req and req['method'] in ('manage.write', 'hub.inbox', 'hub.receipt'):
                req['params' if req['method'] != 'hub.receipt' else 'context'].update(actor=ACTOR, ticket=T77)
        want['operations'][cid(op)]['scope'].update(actor=ACTOR, ticket=T77)
        want['operations'][cid(op)]['params'].update(actor=ACTOR, ticket=T77)
        for row in want['audit'] + want['changes']:
            row.update(actor=ACTOR, ticket=T77)
        cases[name] = (body, want)

    for name, (body, want) in cases.items():
        want['base_files'] = hexed(s0)
        want['has_staged_boundary'] = bool(want['changes'])
        operations = {}
        for op_id, op in want['operations'].items():
            req = next(step['send'] for step in body['steps']
                       if step.get('send', {}).get('correlation_id') == op_id)
            # Receivers retain the normalized canonical request/intent, never alias spelling.
            req = dict(req, method={'debug.write': 'manage.write'}.get(req['method'], req['method']))
            intent = {k: req.get(k) for k in ('method', 'target', 'params', 'context')}
            saved_scope = {k: v for k, v in op['scope'].items() if v is not None}
            operations[op_id] = dict(request=req, intent=hashlib.sha256(wire.encode(intent)).hexdigest(),
                                     scope=saved_scope, receipt=op['receipt'], response=None)
        want['receiver'] = dict(active_step=None, retired_wakes=[], cancellations={}, rejected_actions={},
                                operations=operations, pending=[], messages=want.get('messages', {}), audit=want['audit'])
        dump(ROOT / 'conformance/hub2' / f'{name}.json', body)
    dump(ROOT / 'crates/coglet-runtime/examples/support/router2-manage-expected.json', dict(
        target=TARGET, actor=ACTOR, foreign_actor=FOREIGN, code_revision=h_code,
        code_files={p: raw.hex() for p, raw in sorted(code.items())},
        initial_writes=[dict(path=DATA, hex=b'original'.hex())],
        hashes=dict(initial=h0, written=h1),
        cases={name: expected for name, (_, expected) in cases.items()}))


if __name__ == '__main__':
    generate()

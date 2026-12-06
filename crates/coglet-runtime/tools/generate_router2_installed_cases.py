#!/usr/bin/env python3
"""Generate router2 installed signed-patch CAS/recovery cases and expectations.

Replaces the four removed Git-publication observations (fetch-published-*) with
current-2.0 `manage.patch` evidence against an INSTALLED coglet: identical
retry keeps the original receipt, equal/older generations and stale bases
conflict, a generation jump plus successor delta CAS applies, and everything is
re-observed after the original handler/Authority/WAL are reopened.

Everything here is neutral Python/OpenSSL: Ed25519 signatures (hub patch key,
coglet delegation key), deterministic CBOR (`conformance/wire.py`), Git SHA-256
code-tree hashes, request digests and the CAS outcome model are computed from
the spec in this file. No runtime reply, receiver API or Rust helper feeds an
expected value. The ABI module and provenance record are SYNTHETIC valid
fixtures (installed CAS only): not a qualified build, not native Wasm execution,
not daemon process death, and the raw seam bypasses Kernel sender policy.

Usage: generate_router2_installed_cases.py [--out-conformance DIR] [--out-expected FILE]
"""
from pathlib import Path
import argparse
import copy
import hashlib
import importlib.util
import json
import subprocess
import sys
import tempfile
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
PREINSTALL = ROOT / 'crates/coglet-runtime/tools/manage-preinstall-conformance.py'
spec = importlib.util.spec_from_file_location('preinstall_inputs', PREINSTALL)
assert spec is not None and spec.loader is not None
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
wire = module.wire
NOW = 1_800_000_000
METHODS = ['manage.patch', 'hub.install', 'hub.receipt', 'hub.status']


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def cid(n):
    return f'{n:02x}' * 16


def match(value):
    return dict(match=value, within_ms=4000)


class Scenario:
    """Spec model of one installed target. Receipts come from this model."""

    def __init__(self, inputs, device, delegation, context=None):
        self.i = inputs
        self.context = context or dict(actor='hub:' + inputs.hub)
        self.authority: dict[str, Any] | None = None
        self.controls = {}
        self.device = device
        self.delegation = delegation
        self.steps = []
        self.ops = {}          # operation id -> expected SQL custody row
        self.audit = {}        # operation id -> expected audit row
        self.reopen_after = []  # completed-terminal counts after which to reopen
        self.replies = 0
        self.files = {}
        self.tree = None
        self.generation = None
        self.watermark = None  # installed/staged durable watermark (str) or None
        self.staging = None
        self.snapshots = {}
        self.revisions = []

    def checkpoint(self):
        if self.generation is not None:
            self.snapshots[str(self.replies)] = copy.deepcopy(self.expected())

    # -- request/receipt builders -------------------------------------------------
    def receipt(self, op, state, code=None):
        # Spec shape: {operation_id,state,step,error}; error non-null iff failed.
        # A failed CAS refusal commits no step (null); the human message is
        # implementation text, so only the stable error code is expected.
        if state == 'failed':
            return dict(operation_id=cid(op), state=state, step=None, error=dict(code=code, message='Router code application refused', retryable=False))
        return dict(operation_id=cid(op), state=state, step=0, error=None)

    @staticmethod
    def receipt_match(op, receipt):
        return match(dict(type='reply', correlation_id=cid(op), result=receipt))

    def terminal(self, op, state, code=None):
        return self.receipt_match(op, self.receipt(op, state, code))

    def transfer(self, request, data):
        correlation = request['correlation_id']
        allowance = min(65536, len(data))
        assert len(data) <= 65536 and len(data) <= 32768, 'single-chunk fixtures only'
        return [dict(send=request), match(dict(type='credit', correlation_id=correlation, bytes=allowance)),
                dict(send=dict(type='chunk', correlation_id=correlation, offset=0, hex=data.hex())),
                dict(send=dict(type='end', correlation_id=correlation))]

    def unary(self, op, method, params, terminal):
        req = dict(correlation_id=cid(op), method=method, target=self.i.target, params=params,
                   context=copy.deepcopy(self.context), timeout_ms=10000)
        self.steps += [dict(send=req), terminal]
        self.replies += 1
        self.checkpoint()
        return req

    def reopen(self):
        self.reopen_after.append(self.replies)

    def status(self, op):
        self.unary(op, 'hub.status', {}, match(dict(type='reply', correlation_id=cid(op), **{
            'result.state': 'stopped', 'result.pending': 0, 'result.step': 0,
            'result.generation': self.generation, 'result.live_tree': self.tree})))

    def poll(self, op, original):
        self.unary(op, 'hub.receipt', dict(operation_id=cid(original)),
                   self.receipt_match(op, self.original_receipt(original)))

    def original_receipt(self, original):
        return self.receipt(2, 'applied') if original == 2 else self.ops[cid(original)]['receipt']

    def scoped_poll(self, op, original, context, target=None, error=None):
        request = dict(method='hub.receipt', target=target or self.i.target,
                       correlation_id=cid(op), timeout_ms=10000,
                       params=dict(operation_id=cid(original)), context=context)
        terminal = (dict(type='error', correlation_id=cid(op),
                         error=dict(code=error, message=error, retryable=False)) if error else
                    dict(type='reply', correlation_id=cid(op), result=self.original_receipt(original)))
        self.steps += [dict(send=request), match(terminal)]
        self.replies += 1
        self.checkpoint()

    # -- operations ----------------------------------------------------------------
    def record(self, op, request, raw, patch, state, code):
        receipt = self.receipt(op, state, code)
        digest = sha(wire.encode({k: request[k] for k in ('method', 'params', 'context')}))
        self.ops[cid(op)] = dict(operation_id=cid(op), target=self.i.target, digest=digest, request=request,
                                 patch_hex=raw.hex(), grant_generation='7', delegation_generation='9',
                                 device=self.device, receipt=receipt)
        self.audit[cid(op)] = dict(operation_id=cid(op), target=self.i.target, digest=digest,
                                   actor=self.context['actor'], ticket=self.context.get('ticket'), generation=str(patch['generation']),
                                   revision=patch['revision'], outcome=receipt, completed_at=str(NOW))

    def stage_and_install(self):
        patch = self.i.patch(5, self.i.files)
        raw = wire.encode(patch)
        request = self.i.request(1, raw)
        request['context'] = copy.deepcopy(self.context)
        self.steps += self.transfer(request, raw)
        self.steps.append(self.terminal(1, 'applied'))
        self.replies += 1
        self.record(1, request, raw, patch, 'applied', None)
        self.root_patch = copy.deepcopy(patch)
        self.root_files = dict(self.i.files)
        self.files = dict(self.i.files)
        self.tree = self.initial_tree = patch['revision']
        self.generation = 5
        self.watermark = None  # root staging fences 5; SQL installed mark starts on reconciliation
        self.install_request = dict(correlation_id=cid(2), method='hub.install', target=self.i.target,
                                    params=dict(initial=patch['revision'], delegation=self.delegation),
                                    context=copy.deepcopy(self.context), timeout_ms=10000)
        self.steps += [dict(send=self.install_request),
                       match(dict(type='reply', correlation_id=cid(2), **{
                           'result.operation_id': cid(2), 'result.state': 'applied', 'result.error': None}))]
        self.replies += 1
        self.checkpoint()
        self.status(3)

    def delta(self, op, generation, changes, base=None, expect=None):
        """Send one signed manage.patch delta. `changes` maps path -> hex|None(delete).
        `expect` None applies on the CAS model; otherwise a conflict code string."""
        base = self.tree if base is None else base
        full = dict(self.files) if base == self.tree else None
        assert full is not None or expect, 'stale bases must be expected failures'
        candidate = dict(full or self.files)
        for path, value in changes.items():
            if value is None:
                candidate.pop(path, None)
            else:
                candidate[path] = value
        patch = dict(base=base, revision=module.code_tree(candidate), generation=generation,
                     files=[dict(path=p, **({} if v is None else dict(bytes=v))) for p, v in sorted(changes.items())])
        self.i.sign(patch)
        raw = wire.encode(patch)
        request = self.i.request(op, raw)
        request['context'] = copy.deepcopy(self.context)
        # Model: apply iff base is current and generation strictly exceeds the watermark.
        if expect is None:
            assert generation > int(self.watermark or self.generation)
        else:
            assert expect == 'conflict'
            assert base != self.tree or generation <= int(self.watermark or self.generation)
        state, code = ('applied', None) if expect is None else ('failed', expect)
        self.steps += self.transfer(request, raw)
        self.steps.append(self.terminal(op, state, code))
        self.replies += 1
        self.record(op, request, raw, patch, state, code)
        if expect is None:
            self.revisions.append(dict(patch=patch, operation_id=cid(op), intent=self.ops[cid(op)]['digest'],
                                       scope=dict(**self.context, method='manage.patch'),
                                       code_files={'/code/'+p:v for p,v in sorted(candidate.items())}))
            self.files, self.tree, self.generation, self.watermark = candidate, patch['revision'], generation, str(generation)
        self.checkpoint()
        return request, raw

    def retry(self, op):
        row = self.ops[cid(op)]
        request = row['request']
        raw = bytes.fromhex(row['patch_hex'])
        self.steps += self.transfer(request, raw)
        self.steps.append(self.receipt_match(op, row['receipt']))
        self.replies += 1
        self.checkpoint()

    def expected(self):
        install = dict(self.ops)
        result = dict(
            reopen_after=list(self.reopen_after),
            root_patch=self.root_patch, root_files=self.root_files, revisions=copy.deepcopy(self.revisions),
            live_tree=self.tree, generation=self.generation, watermark=self.watermark,
            code_files={'/code/' + p: v for p, v in sorted(self.files.items())},
            operations=[install[k] for k in sorted(install)],
            audit=[self.audit[k] for k in sorted(self.audit)],
            # Install's staged candidate is original custody; installed deltas
            # (applied or failed) never rewrite it.
            staging=[dict(hub=self.i.hub, target=self.i.target, generation='5', revision=self.initial_tree,
                          operation_id=cid(1), files=self.root_files)],
            install_request=self.install_request,
            install_intent=sha(wire.encode(dict(peer=self.i.hub, **{k:self.install_request[k] for k in ("method","target","params","context")}))))
        if self.authority is not None:
            result['authority'] = copy.deepcopy(self.authority)
            result['controls'] = copy.deepcopy(self.controls)
        return result


def build(directory):
    inputs = module.Inputs(directory)
    inputs.files.pop('payload')  # small synthetic code tree; payload arrives as deltas
    device_key = Path(directory) / 'device.der'
    device_key.write_bytes(bytes.fromhex('302e020100300506032b657004220420') + bytes([5]) * 32)
    device = subprocess.run(['openssl', 'pkey', '-inform', 'DER', '-in', str(device_key), '-pubout', '-outform', 'DER'],
                            check=True, capture_output=True).stdout[12:].hex()
    statement = dict(purpose='delegation', hub=inputs.hub, device=device, coglet=inputs.target,
                     generation=9, expires=NOW + 1000, methods=METHODS)
    signing = Path(directory) / 'delegation-input'
    signing.write_bytes(b'coglet/hub/0:delegation\n' + wire.encode(statement))
    signature = subprocess.run(['openssl', 'pkeyutl', '-sign', '-rawin', '-keyform', 'DER', '-inkey', str(inputs.keys[1]),
                                '-in', str(signing)], check=True, capture_output=True).stdout.hex()
    delegation = dict(statement=statement, signer=inputs.public[1], signature=signature)
    hx = lambda text: text.encode().hex()

    cases = {}

    def case(name, description, script):
        s = Scenario(inputs, device, delegation)
        s.stage_and_install()
        script(s)
        cases[name] = (description, s)

    def identical(s):
        s.delta(0x10, 6, dict(payload=hx('alpha')))
        s.status(0x11)
        s.retry(0x10)
        s.poll(0x12, 0x10)
        s.reopen()
        s.status(0x13)
        s.retry(0x10)
        s.poll(0x14, 0x10)
        s.poll(0x15, 1)
        s.unary(0x16, 'hub.install', s.install_request['params'], match(dict(
            type='reply', correlation_id=cid(0x16), **{'result.operation_id': cid(2), 'result.state': 'applied'})))
        s.status(0x17)
    case('installed-identical-retry',
         'Installed delta applies once; exact retries before and after original handler/Authority/WAL reopen return '
         'the retained original receipt without a second CAS, audit row or generation movement.', identical)

    def catch_up(s):
        s.delta(0x20, 9, dict(payload=hx('jumped')))      # generations 6..8 skipped
        s.status(0x21)
        s.delta(0x22, 10, dict(payload=None, notes=hx('catch-up')))  # delete + add successor
        s.status(0x23)
        s.reopen()
        s.status(0x24)
        s.poll(0x25, 0x20)
        s.poll(0x26, 0x22)
    case('installed-successor-catch-up',
         'Strictly higher generations apply as true deltas over the live base (jump 5->9, then delete+add at 10); '
         'live tree, generation and both original receipts survive reopen.', catch_up)

    def equal(s):
        s.delta(0x30, 6, dict(payload=hx('alpha')))
        s.delta(0x31, 6, dict(payload=hx('beta')), expect='conflict')   # equal generation, correct base
        s.status(0x32)
        s.retry(0x31)
        s.reopen()
        s.status(0x33)
        s.retry(0x31)
        s.retry(0x30)
        s.delta(0x34, 7, dict(payload=hx('gamma')))                      # failure did not wedge CAS
        s.status(0x35)
    case('installed-equal-generation-conflict',
         'A different operation at the already-applied generation conflicts and changes nothing; its failed receipt '
         'and the original applied receipt are retained across reopen, and the next higher generation still applies.', equal)

    def older(s):
        s.delta(0x40, 7, dict(payload=hx('alpha')))
        base0 = s.ops[cid(1)] and module.code_tree(s.i.files)
        s.delta(0x41, 6, dict(payload=hx('older')), expect='conflict')   # older generation, current base
        s.delta(0x42, 8, dict(payload=hx('stale')), base=base0, expect='conflict')  # stale base, higher generation
        s.status(0x43)
        s.reopen()
        s.status(0x44)
        s.retry(0x41)
        s.retry(0x42)
        s.delta(0x45, 8, dict(payload=hx('beta')))
        s.status(0x46)
    case('installed-older-generation-conflict',
         'Older generation (current base) and stale base (newer generation) both conflict without moving the live '
         'tree or watermark; failed receipts persist across reopen and generation 8 on the live base then applies.', older)

    # Original acceptance: SQL staging, install-specific WAL and managed WAL
    # receipts, with independently granted actor/ticket/target negative controls.
    context = dict(actor=inputs.target, ticket=cid(0xa0))
    other_ticket = dict(actor=inputs.target, ticket=cid(0xa1))
    other_actor = dict(actor='hub:' + inputs.hub, ticket=cid(0xa0))
    absent_ticket = dict(actor=inputs.target)
    second_key = Path(directory) / 'second-target.der'
    second_key.write_bytes(bytes.fromhex('302e020100300506032b657004220420') + bytes([4]) * 32)
    second_public = subprocess.run(['openssl', 'pkey', '-inform', 'DER', '-in', str(second_key),
                                    '-pubout', '-outform', 'DER'], check=True, capture_output=True).stdout[12:].hex()
    second_target = 'coglet:' + second_public
    second_statement = dict(statement, coglet=second_target)
    signing.write_bytes(b'coglet/hub/0:delegation\n' + wire.encode(second_statement))
    second_signature = subprocess.run(['openssl', 'pkeyutl', '-sign', '-rawin', '-keyform', 'DER',
                                      '-inkey', str(second_key), '-in', str(signing)], check=True, capture_output=True).stdout.hex()
    second_delegation = dict(statement=second_statement, signer=second_public, signature=second_signature)
    s = Scenario(inputs, device, delegation, context)
    scopes = [dict(peer=inputs.hub, actor=c['actor'], ticket=c.get('ticket', ''), method=m, target=t,
                   expires=str(NOW + (10 if c == context and t == inputs.target and m in ('manage.patch', 'hub.install') else 1000)),
                   generation='7')
              for c in (context, other_ticket, other_actor, absent_ticket)
              for t in (inputs.target, second_target) for m in METHODS]
    scopes.sort(key=lambda r: (r['actor'], r['ticket'], r['method'], r['target']))
    s.authority = dict(scopes=scopes, ended_tickets=[], now=NOW,
                       second_target=second_target, second_delegation=second_delegation)
    s.stage_and_install()
    s.delta(0x10, 6, dict(payload=hx('ticket-owned')))
    next_id = 0x20

    def probe(original, ctx, target=None, error=None):
        nonlocal next_id
        s.scoped_poll(next_id, original, ctx, target, error)
        next_id += 1

    def live_matrix():
        for original in (1, 2, 0x10):
            probe(original, context)
            for foreign in (other_actor, other_ticket, absent_ticket):
                probe(original, foreign, error='not_found')
            probe(original, context, second_target, 'not_found')
            probe(0xee, context, error='not_found')

    live_matrix()
    s.reopen()
    s.retry(0x10)
    live_matrix()
    # Only the original-method scopes expire. Receipt/enrollment/delegation stay
    # live: not_found must be original-method gating, not mismatched ticket scope.
    s.controls[str(s.replies)] = dict(now=NOW + 10)
    s.authority['now'] = NOW + 10
    for phase in range(2):
        for original in (1, 2, 0x10, 0xee):
            probe(original, context, error='not_found')
        if phase == 0:
            s.reopen()
    # A real ticket end removes its still-live receipt grant and persists a
    # tombstone. Unrelated ticket authority remains live as a separate control.
    s.controls[str(s.replies)] = dict(end_ticket=context)
    s.authority['scopes'] = [row for row in s.authority['scopes']
                             if (row['actor'], row['ticket']) != (context['actor'], context['ticket'])]
    s.authority['ended_tickets'] = [context]
    for phase in range(2):
        for original in (1, 2, 0x10, 0xee):
            probe(original, context, error='permission_denied')
        probe(0x10, other_ticket, error='not_found')
        if phase == 0:
            s.reopen()
    cases['original-actor-ticket-receipt-reopen'] = (
        'Original coglet actor/ticket receipts for preinstall patch, install and installed delta; fully authorized '
        'foreign actor/ticket/absent-ticket/target and unknown ID nondisclosure, exact retry and real receiver/Authority/WAL '
        'reopen; original-method expiry and durable ticket end are distinct. No daemon crash or sender-policy claim.', s)

    return inputs, device, delegation, cases


def generate(conformance, expected_path):
    with tempfile.TemporaryDirectory(prefix='router2-installed-') as directory:
        inputs, device, delegation, cases = build(directory)
    expected = dict(hub=inputs.hub, target=inputs.target, actor='hub:' + inputs.hub, device=device,
                    delegation=delegation, now=NOW, cases={},
                    scopes=[dict(peer=inputs.hub, actor='hub:' + inputs.hub, ticket='', method=m, target=inputs.target,
                                 expires=str(NOW + 1000), generation='7') for m in sorted(METHODS)])
    for name, (description, s) in cases.items():
        # The original-scope matrix also reopens every checkpoint and runs all
        # isolated SQL/WAL corruption controls after the final wire reply. The
        # former 30s whole-fixture limit killed mutant 11 during VACUUM INTO,
        # after all protocol operations completed. Give only this fixture's
        # completion/oracle work more time; request deadlines and match windows
        # below remain byte-for-byte unchanged.
        completion_ms = 120000 if name == 'original-actor-ticket-receipt-reopen' else 30000
        body = dict(name=name, peer_role='hub', fixtures=['hub2.' + name], description=description,
                    timeout_ms=completion_ms, steps=s.steps)
        (conformance / f'{name}.json').write_text(json.dumps(body, indent=2) + '\n')
        expected['cases'][name] = s.expected()
        expected['cases'][name]['checkpoints'] = s.snapshots
        if s.authority is not None:
            # Retain every checkpoint without repeating unchanged signed bytes.
            states, checkpoints = {}, {}
            for completed, snapshot in s.snapshots.items():
                snapshot.pop('controls', None)
                snapshot.pop('reopen_after', None)
                key = sha(json.dumps(snapshot, sort_keys=True).encode())
                states[key] = snapshot
                checkpoints[completed] = key
            expected['cases'][name]['states'] = states
            expected['cases'][name]['checkpoints'] = checkpoints
    expected_path.write_text(json.dumps(expected, indent=2) + '\n')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--out-conformance', type=Path, default=ROOT / 'conformance/hub2')
    parser.add_argument('--out-expected', type=Path,
                        default=ROOT / 'crates/coglet-runtime/examples/support/router2-installed-expected.json')
    args = parser.parse_args()
    args.out_conformance.mkdir(parents=True, exist_ok=True)
    generate(args.out_conformance, args.out_expected)

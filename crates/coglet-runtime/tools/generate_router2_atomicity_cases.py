#!/usr/bin/env python3
"""Neutral inputs and independent expectations for queued-revocation atomicity.

Real native WAMR holds an unresolved attempt; ticketed and ticketless manage.write
requests queue behind it over the real wire. No observed wire response or
production state supplies an expected value: receiver ledgers, audit rows and
file maps below are derived only from the spec rules

  * a ticket ending cancels its exact (actor, ticket) unapplied writes
    (spec/hub-protocol.md: "A ticket ending revokes its grants and cancels its
    unapplied writes");
  * any other revocation fails unapplied writes `permission_denied`;
  * no other scope's queued work, and no committed file, is changed.

Not a sender-relay, mock-engine or Kernel-policy qualification.
"""
from pathlib import Path
import argparse
import importlib.util
import json
import sys
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location('boundary_inputs', Path(__file__).with_name('generate_router2_boundary_cases.py'))
assert spec is not None and spec.loader is not None
boundary = importlib.util.module_from_spec(spec)
spec.loader.exec_module(boundary)
native, base = boundary.native, boundary.base
HUB, TARGET, ACTOR = native.HUB, native.TARGET, native.ACTOR
cid = native.cid
METHODS = (*native.LIFECYCLE_METHODS, 'manage.write')
TICKET = 'ab' * 16
OTHER_TICKET = 'cd' * 16
W_TICKETED, W_PLAIN = 0x30, 0x31
RECEIPT_CROSS, RECEIPT_PLAIN = 0x32, 0x33
PATH_TICKETED, PATH_PLAIN = '/data/ticketed.txt', '/data/plain.txt'
TEXT_TICKETED, TEXT_PLAIN = 'ticketed\n', 'plain\n'
CASES = ('queued-revocation-ticket-end', 'queued-revocation-grant-revoked', 'queued-revocation-crash-atomicity')
DESCRIPTIONS = {
    'queued-revocation-ticket-end': 'Real native hold queues a ticketed and a ticketless manage.write over the wire; the exact ticket then ends durably. The original-WAL oracle proves the ticketed write is cancelled (not failed, never applied), the ticketless sibling applies once, ended-ticket retry is denied without WAL change and the cross-scope receipt read is not_found.',
    'queued-revocation-grant-revoked': 'Control: a durable higher-generation tombstone of exactly manage.write (ticket NOT ended) while the real native step stays live. Ordinary grant revocation fails the queued ticketed write permission_denied with no file effect; exact retry is denied, receipt scope isolation holds and the original WAL is unchanged.',
    'queued-revocation-crash-atomicity': 'Real peer process is SIGKILLed after the exact ticket ended and before any receipt publication. Original-WAL bytes keep the queued custody and unresolved native fence with the tombstone durable in SQLite. After reopen the fence holds: nothing is published, applied or appended, and a second reopen is idempotent. Cancellation publication is proven only by queued-revocation-ticket-end; a crash during publication is not exercised.',
}


def write_request(op, path, text, h, ticket=None):
    return base.write(op, path, text, h, actor=ACTOR, ticket=ticket)


def receipt_request(op, target_op):
    return native.request(op, 'hub.receipt', dict(operation_id=cid(target_op)))


def ledger_scope(method, ticket=None):
    scope = dict(actor=ACTOR, method=method)
    if ticket:
        scope['ticket'] = ticket
    return scope


def expected(wasm, case):
    held = boundary.expected(wasm)
    m = held['manifest']
    h0 = held['snapshot_hash']
    files0 = {p: bytes.fromhex(h) for p, h in held['files'].items()}
    ticketed = write_request(W_TICKETED, PATH_TICKETED, TEXT_TICKETED, h0, TICKET)
    plain = write_request(W_PLAIN, PATH_PLAIN, TEXT_PLAIN, h0)
    queue: list[tuple[int, Any, Any]] = [(W_TICKETED, ticketed, TICKET)]
    if case == 'queued-revocation-ticket-end':
        queue.append((W_PLAIN, plain, None))

    rec = json.loads(json.dumps(held['receiver']['held']))

    def audit(op, ticket, outcome, step, before, after):
        rec['audit'].append(dict(operation_id=cid(op), actor=ACTOR, ticket=ticket, method='manage.write',
                                 target=TARGET, step=step, before_hash=before, after_hash=after, outcome=outcome))

    for op, req, ticket in queue:
        rec['operations'][cid(op)] = dict(response=None, intent=native.intent(req), request=req,
                                          scope=ledger_scope('manage.write', ticket),
                                          receipt=boundary.receipt(op, 'queued'))
        rec['pending'].append(cid(op))
        audit(op, ticket, 'queued', 0, h0, h0)
    phases = dict(held=dict(receiver=held['receiver']['held'], files=held['files'], staged=None, fenced=True),
                  queued=dict(receiver=json.loads(json.dumps(rec)), files=held['files'], staged=None, fenced=True))
    # The hold's own guest failure is the real WAMR wall budget, as in boundary.
    hold = boundary.HOLD
    error = dict(code='unavailable', message='unavailable', retryable=False)
    failed = boundary.receipt(hold, 'failed', error=error)
    rec['operations'][cid(hold)]['receipt'] = failed
    rec['operations'][cid(hold)]['response'] = dict(step=1, receipt=failed)
    rec['active_step'] = None
    rec['pending'] = [p for p in rec['pending'] if p != cid(hold)]
    rec['audit'].append(dict(operation_id=cid(hold), actor=ACTOR, ticket=None, method='manage.step',
                             target=TARGET, step=1, before_hash=h0, after_hash=h0, outcome='failed'))
    staged = None
    for op, req, ticket in queue:
        if case == 'queued-revocation-grant-revoked':
            code = dict(code='permission_denied', message='permission_denied', retryable=False)
            rec['operations'][cid(op)]['receipt'] = boundary.receipt(op, 'failed', error=code)
            rec['operations'][cid(op)]['response'] = None
            audit(op, ticket, 'failed', 1, h0, h0)
        elif ticket:  # ended exact ticket: cancelled, original scope retained, nothing applied
            rec['operations'][cid(op)]['receipt'] = boundary.receipt(op, 'cancelled')
            audit(op, ticket, 'cancelled', 1, h0, h0)
        else:  # other scope applies exactly once
            # An applied write is a staged boundary change: committed runtime files stay
            # untouched until the next committed native step.
            after = {**files0, PATH_PLAIN: TEXT_PLAIN.encode()}
            h1 = native.snapshot_tree(after)
            staged = dict(changes=[dict(actor=ACTOR, ticket=None, target=TARGET, audit_id=cid(op),
                                        method='manage.write', path=PATH_PLAIN, before=None,
                                        after=TEXT_PLAIN.encode().hex())],
                          files=native.hexed(after))
            rec['operations'][cid(op)]['receipt'] = boundary.receipt(op, 'applied', 1)
            audit(op, ticket, 'applied', 1, h0, h1)
        rec['pending'] = [p for p in rec['pending'] if p != cid(op)]
    rec['pending'] = []
    final = 'recovered' if case == 'queued-revocation-crash-atomicity' else 'final'
    phases[final] = dict(receiver=rec, files=held['files'], staged=staged, fenced=False)
    if case == 'queued-revocation-crash-atomicity':
        # SIGKILL leaves the native attempt unresolved. Restart keeps unknown guest
        # attempts fenced (receiver_pending never re-selects them), so the accepted
        # queue keeps its exact custody: no receipt is invented, nothing is applied.
        phases[final] = dict(receiver=phases['queued']['receiver'], files=held['files'], staged=None, fenced=True)
    pre_sends = wire_steps(case, h0)[1]
    return dict(held, phases=phases, case=case, final_phase=final,
                lifecycle_methods=list(METHODS), ticket=TICKET,
                requests=dict(held['requests'], ticketed=ticketed, plain=plain),
                pre_sends=pre_sends, never_applied=[PATH_TICKETED],
                                write_paths=['/data/'])


def wire_steps(case, h0):
    """Wire frames only, plus how many leading sends precede the revocation."""
    queued = lambda op: native.reply(op, result=boundary.receipt(op, 'queued'))
    t = write_request(W_TICKETED, PATH_TICKETED, TEXT_TICKETED, h0, TICKET)
    p = write_request(W_PLAIN, PATH_PLAIN, TEXT_PLAIN, h0)
    out = [base.send(t), queued(W_TICKETED), base.send(t), queued(W_TICKETED)]
    if case == 'queued-revocation-ticket-end':
        out += [base.send(p), queued(W_PLAIN)]
    pre = sum('send' in s for s in out)
    if case == 'queued-revocation-crash-atomicity':
        return out, pre
    # Ended ticket / tombstoned manage.write grant: exact retry is refused with no receipt disclosure.
    # Settlement waits for the real 4s guest wall budget plus the receiver driver tick.
    out += [base.send(t), dict(native.error(W_TICKETED, 'permission_denied'), within_ms=30000)]
    cross = receipt_request(RECEIPT_CROSS, W_TICKETED)
    out += [base.send(cross), native.error(RECEIPT_CROSS, 'not_found')]
    if case == 'queued-revocation-ticket-end':
        own = receipt_request(RECEIPT_PLAIN, W_PLAIN)
        out += [base.send(own), native.reply(RECEIPT_PLAIN, result=boundary.receipt(W_PLAIN, 'applied', 1))]
    return out, pre


def generate(h0):
    for case in CASES:
        steps, _ = wire_steps(case, h0)
        body = dict(name=case, peer_role='hub', fixtures=['hub2.' + case], timeout_ms=60000,
                    description=DESCRIPTIONS[case], steps=steps)
        base.dump(ROOT / 'conformance/hub2' / f'{case}.json', body)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--wasm')
    parser.add_argument('--case', choices=CASES)
    parser.add_argument('--generate', action='store_true')
    args = parser.parse_args()
    if args.generate:
        wasm = Path(args.wasm).read_bytes()
        generate(boundary.expected(wasm)['snapshot_hash'])
    else:
        json.dump(expected(Path(args.wasm).read_bytes(), args.case), sys.stdout, sort_keys=True)

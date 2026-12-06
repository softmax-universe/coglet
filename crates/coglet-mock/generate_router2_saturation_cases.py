#!/usr/bin/env python3
"""Neutral inputs and independent expectations for saturated-stream control fairness.

Every request frame, scripted reply and expected wire outcome below is derived only
from spec/hub-protocol.md ("Fixtures and conformance" scheduling rules) and
crates/coglet-proto/src/scheduler.rs *as a specification*; no observed reply or
production state supplies an expected value:

  * at most 16 concurrent streams per authenticated peer, 15 of them bulk;
  * slot 16 is provisional until classified: a non-control method is refused
    immediately with retryable `resource_exhausted`, a control method
    (hub.stop / hub.cancel / hub.health / hub.receipt) is serviced;
  * a refused request does not consume its operation ID and never reaches the
    handler; after capacity returns the exact same frame is admitted once.

`python3 generate_router2_saturation_cases.py --write` regenerates the fixtures;
`--case NAME` prints the expectation JSON consumed by `router2_saturation_peer`.
"""
from pathlib import Path
import argparse
import hashlib
import json
import sys

ROOT = Path(__file__).resolve().parents[2]
HUB = '8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394'
TARGET = 'coglet:ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1'
ACTOR = f'hub:{HUB}'
HELD_TIMEOUT_MS = 10000
CASES = ('saturated-bulk-control-fairness', 'saturated-slot-sixteen-control-fairness')
DESCRIPTIONS = {
    'saturated-bulk-control-fairness': 'Real encrypted QUIC session: fifteen bulk manage.write streams are held unresolved by the receiving device. A sixteenth bulk stream is refused retryable resource_exhausted without reaching the handler or consuming its operation ID, while hub.receipt, hub.cancel and hub.stop are each serviced immediately and observed completing before any held bulk stream. After the held streams are released the identical refused frame is admitted exactly once and all fifteen held replies are exact.',
    'saturated-slot-sixteen-control-fairness': 'Fourteen held bulk streams plus one held control stream occupy fifteen slots, so bulk count stays below its cap yet slot sixteen is provisional: a bulk request is refused (again on retry) while hub.cancel is serviced and the held streams stay unresolved. Releasing only the slow control returns one slot and the identical bulk frame is then admitted once. Rate and size limits are not exercised.',
}


def cid(n):
    return (bytes([n]) * 16).hex()


def request(n, method, params, timeout_ms=2000, context=True):
    frame = dict(correlation_id=cid(n), method=method, target=TARGET, params=params, timeout_ms=timeout_ms)
    if context:
        frame['context'] = dict(actor=ACTOR)
    return frame


def write(n, timeout_ms=HELD_TIMEOUT_MS):
    text = f'saturated {n}\n'
    return request(n, 'manage.write', dict(path=f'/data/saturated-{n}.txt', text=text,
                                           expected_hash=hashlib.sha256(b'').hexdigest(), actor=ACTOR),
                   timeout_ms=timeout_ms, context=False)


def receipt(op, state='applied', step=0):  # type: ignore[no-untyped-def]
    return dict(operation_id=op, state=state, step=step, error=None)


def reply(frame):
    """Scripted device answer derived from the request alone."""
    method = frame['method']
    if method in ('hub.receipt', 'hub.cancel'):
        op = frame['params']['operation_id']
        result = receipt(op, 'cancelled', None) if method == 'hub.cancel' else receipt(op)
    elif method == 'hub.stop':
        result = receipt(frame['correlation_id'])
    else:
        result = receipt(frame['correlation_id'])
    return dict(type='reply', correlation_id=frame['correlation_id'], result=result)


def refused(frame):
    return dict(type='error', correlation_id=frame['correlation_id'],
                error=dict(code='resource_exhausted', message='resource_exhausted', retryable=True))


def build(case):
    """Return ordered steps [(frame, kind)] plus held/release expectations.

    kind: held | refused | control | admitted.  `release` maps a step index to the
    held correlation IDs the peer frees BEFORE forwarding that step.
    """
    steps, release = [], {}
    if case == 'saturated-bulk-control-fairness':
        held = [write(0x40 + i) for i in range(15)]
        steps += [(f, 'held') for f in held]
        overflow = write(0x4f, 2000)
        steps.append((overflow, 'refused'))
        steps.append((request(0x50, 'hub.receipt', dict(operation_id=cid(0x40))), 'control'))
        steps.append((request(0x51, 'hub.cancel', dict(operation_id=cid(0x41))), 'control'))
        steps.append((request(0x52, 'hub.stop', {}), 'control'))
        steps.append((request(0x53, 'hub.receipt', dict(operation_id=cid(0x42))), 'control'))
        release[len(steps)] = [f['correlation_id'] for f in held]
        steps.append((overflow, 'admitted'))
    elif case == 'saturated-slot-sixteen-control-fairness':
        held = [write(0x40 + i) for i in range(14)]
        slow = request(0x5f, 'hub.receipt', dict(operation_id=cid(0x40)), HELD_TIMEOUT_MS)
        steps += [(f, 'held') for f in held] + [(slow, 'held')]
        overflow = write(0x4f, 2000)
        steps.append((overflow, 'refused'))
        steps.append((request(0x50, 'hub.cancel', dict(operation_id=cid(0x41))), 'control'))
        steps.append((overflow, 'refused'))
        release[len(steps)] = [slow['correlation_id']]
        steps.append((overflow, 'admitted'))
    else:
        raise SystemExit(f'unknown case {case}')
    return steps, release


def expected(case):
    steps, release = build(case)
    held = [f['correlation_id'] for f, kind in steps if kind == 'held']
    return dict(
        case=case, held=held,
        release={str(i): ids for i, ids in release.items()},
        kinds=[kind for _, kind in steps],
        requests=[frame for frame, _ in steps],
        replies=[refused(f) if kind == 'refused' else reply(f) for f, kind in steps],
        # Exact handler invocation order the device must observe (refused frames never).
        handler_order=[f['correlation_id'] for f, kind in steps if kind != 'refused'],
    )


def fixture(case):
    out = []
    for frame, kind in build(case)[0]:
        out.append(dict(send=frame))
        if kind != 'held':
            want = refused(frame) if kind == 'refused' else reply(frame)
            out.append({'match': flatten(want), 'within_ms': 8000})
    return dict(name=case, peer_role='hub', fixtures=['hub2.' + case], timeout_ms=60000,
                description=DESCRIPTIONS[case], steps=out)


def flatten(value, prefix=''):
    flat = {}
    for key, item in value.items():
        if isinstance(item, dict):
            flat.update(flatten(item, f'{prefix}{key}.'))
        else:
            flat[f'{prefix}{key}'] = item
    return flat


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--case')
    parser.add_argument('--write', action='store_true')
    args = parser.parse_args()
    if args.write:
        for case in CASES:
            (ROOT / f'conformance/hub2/{case}.json').write_text(json.dumps(fixture(case), indent=2) + '\n')
        return
    if args.case not in CASES:
        raise SystemExit('--case or --write required')
    json.dump(expected(args.case), sys.stdout)


if __name__ == '__main__':
    main()

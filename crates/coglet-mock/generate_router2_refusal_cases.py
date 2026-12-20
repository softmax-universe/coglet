#!/usr/bin/env python3
"""Neutral router2 refusal vectors, not completion of the full refusal group.

Removed-Git vectors require the normative correlated nonretryable invalid_argument
without dispatch. debug.* aliases require a separate dated-clock proof.
"""
from pathlib import Path
import copy
import json

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT  # frozen historical INPUT only, not responses
DEVICE = 'ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1'
TOKEN = '11' * 32


def cid(n):
    return f'{n:032x}'


def request(n, method, params):
    return dict(method=method, target=None, correlation_id=cid(n), timeout_ms=2000, params=params)


def health(n):
    return request(n, 'hub.health', dict(device=DEVICE, uptime_ms=1, queue_depth=0,
                                         available_bytes=1048576, coglets=[]))


def operation(req, result=None, error=None):
    want = dict(correlation_id=req['correlation_id'], type='error' if error else 'reply')
    if error:
        want['error.code'] = error
    elif result is not None:
        want['result'] = result
    else:
        want['result.selection.version'] = '2.0'
    return [dict(send=req), dict(match=want, within_ms=2000)]


def generate():
    cases = {}
    def add(name, description, steps):
        cases[name] = dict(name=name, peer_role='device', fixtures=['hub2.' + name],
                           description=description, steps=steps)
    def enroll(n, versions, invite: str | None = TOKEN):
        return request(n, 'hub.enroll', dict(offer=dict(versions=versions), invite=invite))

    steps = []
    for n, versions in enumerate((['0.1'], ['1.0'], ['1.0', '0.1']), 1):
        steps += operation(enroll(n, versions), error='unsupported_version')
    steps += operation(health(4), error='unauthenticated')
    add('refusal-version-obsolete-not-consumed',
        'Obsolete-only offers leave invite, peer, grants and all durable tables unchanged; health remains unauthenticated.', steps)
    steps = operation(enroll(1, ['1.0']), error='unsupported_version')
    steps += operation(enroll(2, ['0.1', '1.0']), error='unsupported_version')
    steps += operation(enroll(3, ['1.0', '2.0'])) + operation(health(4), result={})
    add('refusal-version-obsolete-then-2-0-control',
        'The same unconsumed invite selects exactly 2.0 from a mixed offer after obsolete-only refusals; health works.', steps)
    steps = operation(enroll(1, ['1.0'], None), error='unsupported_version')
    # Exercise admission before a successful re-enrollment could repair volatile state.
    steps += operation(health(2), result={})
    steps += operation(enroll(3, ['2.0'], None)) + operation(health(4), result={})
    add('refusal-version-reenroll-obsolete',
        'An enrolled 2.0 link refuses obsolete re-enrollment without durable change and remains usable at 2.0.', steps)

    for method, original in (('push', 'git-push-activate'), ('fetch', 'fetch-scoped-allowed'), ('refs', None)):
        if original:
            historical = json.loads((SOURCE / f'conformance/fixtures/hub0/conformance/{original}.json').read_text())
            raw = next(s['send'] for s in historical['steps']
                       if s.get('send', {}).get('method') == 'hub.git.' + method)
        else:
            raw = dict(method='hub.git.refs', target='coglet:8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c',
                       params={}, timeout_ms=2000,
                       context=dict(actor='hub:8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394'))
        for enrolled in (False, True):
            frame = copy.deepcopy(raw)
            frame['correlation_id'] = cid(2 if enrolled else 1)
            steps = operation(health(1), result={}) if enrolled else []
            denial = dict(type="error", correlation_id=frame["correlation_id"],
                          **{"error.code": "invalid_argument", "error.message": "invalid_argument", "error.retryable": False})
            steps += [dict(send=frame), dict(match=denial, within_ms=2000)]
            add(f'refusal-removed-{"enrolled" if enrolled else "before-enroll"}-git-{method}',
                'Actual raw QUIC request requires correlated nonretryable invalid_argument for removed method or expired/unverifiable debug alias; original durable state unchanged, same-link canonical control follows. No dispatch or adapter normalization.', steps)
    for name, body in cases.items():
        path = ROOT / f'conformance/hub2/{name}.json'
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(body, indent=2) + '\n')
    return sorted(cases)


if __name__ == '__main__':
    generate()

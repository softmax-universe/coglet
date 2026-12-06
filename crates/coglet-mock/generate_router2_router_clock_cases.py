#!/usr/bin/env python3
"""Router-responder alias window vectors; never an authorization positive.

Device-to-router manage methods have the wrong direction. Before cutoff an
alias must reach the canonical direction refusal (permission_denied), while at
cutoff/unavailable time it must fail name admission (invalid_argument). The
same-ID canonical spelling must still refuse direction, then health succeeds.
"""
from pathlib import Path
import json

ROOT = Path(__file__).resolve().parents[2]
DEVICE = 'ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1'
TARGET = 'coglet:' + '8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c'
ACTOR = 'hub:' + '8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394'


def generate():
    cases = {}
    params = {
        'read': dict(path='/logs/stdout', offset=0, limit=64),
        'write': dict(path='/data/test.txt', text='unchanged', expected_hash='00' * 32,
                      actor=ACTOR),
        'pause': {},
        'step': {},
    }
    for clock in ('before-cutoff', 'cutoff', 'missing-clock'):
        for method, arguments in params.items():
            name = f'refusal-router-alias-{method}-{clock}'
            steps = []
            for spelling in ('debug', 'manage'):
                frame = dict(method=f'{spelling}.{method}', target=TARGET,
                             context=dict(actor=ACTOR), timeout_ms=2000,
                             correlation_id=f'{1:032x}', params=arguments)
                if method == 'write':
                    del frame['context']  # write carries actor/ticket only in params
                code = ('invalid_argument' if spelling == 'debug' and clock != 'before-cutoff'
                        else 'permission_denied')
                steps += [dict(send=frame), dict(match={
                    'type': 'error', 'correlation_id': frame['correlation_id'],
                    'error.code': code, 'error.message': code, 'error.retryable': False,
                }, within_ms=2000)]
            frame = dict(method='hub.health', target=None, timeout_ms=2000,
                         correlation_id=f'{2:032x}', params=dict(device=DEVICE,
                         uptime_ms=1, queue_depth=0, available_bytes=1048576, coglets=[]))
            steps += [dict(send=frame), dict(match=dict(type='reply',
                      correlation_id=frame['correlation_id'], result={}), within_ms=2000)]
            cases[name] = dict(name=name, peer_role='device', fixtures=['hub2.' + name],
                description='Raw device-to-router dated alias and same-ID canonical wrong-direction refusal; all-table no-effect oracle before same-link health. Responder alias clock is independent of valid Kernel authority time.',
                steps=steps)
    for name, case in cases.items():
        destination = ROOT / f'conformance/hub2/{name}.json'
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_text(json.dumps(case, indent=2) + '\n')
    return sorted(cases)


if __name__ == '__main__':
    generate()

#!/usr/bin/env python3
"""Neutral positive production action relay; no expectations use observed replies."""
import importlib.util
from pathlib import Path

_spec = importlib.util.spec_from_file_location('action_inputs', Path(__file__).with_name('generate_router2_action_cases.py'))
assert _spec is not None and _spec.loader is not None
base = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(base)
CASE = 'sender-action-semantic-relay'
CASES = (CASE, 'sender-action-ticketed-semantic-relay')


def fixture(case=CASE):
    action = dict(id=base.cid(0x60), coglet=base.TARGET,
                  capability='expression.set_expression',
                  args=dict(expression='happy', intensity=500, duration_ms=60000),
                  deadline=30_000_000, correlation_id=base.cid(0x61))
    request: dict = dict(method='hub.actions', target=base.TARGET, correlation_id=action['id'],
                   timeout_ms=5000, params=dict(action=action), context=dict(actor=base.ACTOR))
    if case == CASES[1]:
        request['context']['ticket'] = base.cid(0x77)
    match = base.reply(0x60, **{'result.id': action['id'],
                              'result.correlation_id': action['correlation_id'],
                              'result.accepted': True})
    return dict(name=case, peer_role='hub', fixtures=['hub2.' + case], timeout_ms=30000,
                description='Kernel prepare/dispatch into actual DeviceHandler and UID-authenticated SDK semantic expression adapter; independent expression state, original outcome, production durable events relay and cached original-ID retry. Signed native install/start are setup only, not lifecycle sender proof.',
                steps=[base.send(request), match, base.send(request), match])


if __name__ == '__main__':
    for case in CASES:
        base.base.dump(base.ROOT / 'conformance/hub2' / (case + '.json'), fixture(case))

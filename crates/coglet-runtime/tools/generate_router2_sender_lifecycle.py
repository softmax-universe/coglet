#!/usr/bin/env python3
"""Neutral local-1 lifecycle sender schedule; integer-WAT DEV-only, NOT protected R3."""
import importlib.util
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
_spec = importlib.util.spec_from_file_location('lifecycle_inputs', Path(__file__).with_name('generate_router2_manage_cases.py'))
assert _spec is not None and _spec.loader is not None
base = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(base)
CASE = 'sender-lifecycle-deploy-stop-status'
DEVICE = 'e28a8970753332bd72fef413e6b0b2ef1b4aadda7aa2c141f233712a6876b351'
TARGET = 'coglet:772c8a442b7db06e166cfbc1ccbcbcde6f3eba76a4e98ef3ffc519502237d6ef'
WAT = '(module (memory (export "memory") 1 2) (func (export "abi_alloc") (param i32) (result i32) i32.const 0) (func (export "handle") (param i32 i32 i64 i64 i64) (result i32) i32.const 0))'


def generate():
    manifest = dict(version='1.0', id=TARGET, subscriptions=[], required_capabilities=[], exclusive_outputs=[],
                    budgets=dict(compute=10000, compute_mode='wamr-2.4.3-fast-cumulative-v1', memory_pages=2,
                                 wall_time_us=100000, max_events=16, host_bytes=65536))
    raw = json.dumps(manifest, sort_keys=True, separators=(',', ':')).encode()
    tree = base.module.code_tree({'guest.wat': WAT.encode().hex(), 'manifest.json': raw.hex()})
    steps = []
    for n, op in enumerate(('deploy', 'status', 'stop', 'status'), 1):
        params = dict(device=DEVICE, target=TARGET)
        if op == 'deploy':
            params.update(source_tree=tree, build_profile='fixture', delegation_id='fixture')
        request = dict(version='local-1', operation_id=f'{n:02x}' * 16, op=op, timeout_ms=30000, params=params)
        fields = {'version':'local-1', 'operation_id':request['operation_id'], 'op':op,
                  'receipt.state':'applied', 'error':None}
        if op == 'status':
            fields['result.state'] = 'running' if n == 2 else 'stopped'
            fields['result.generation'] = 1
        steps.extend([dict(send=request), dict(match=fields, within_ms=35000)])
    body = dict(name=CASE, peer_role='operator', fixtures=['hub2.' + CASE], timeout_ms=150000,
                description='Actual production Builder/Executor/Service local-1 Unix deploy → status → stop → status on each router listener. Independent real DeviceHandler callback identities, saga children, receiving SQL and original WAL are checked after EOF. Integer-WAT DEV-only build; NOT protected R3 publication or native replay qualification.',
                steps=steps)
    base.dump(ROOT / 'conformance/hub2' / (CASE + '.json'), body)


if __name__ == '__main__':
    generate()

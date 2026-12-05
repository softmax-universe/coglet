#!/usr/bin/env python3
"""Current-router2 start refusal after local capability withdrawal.

Admission is deliberately not bypassed: BOTH independent receiver setups are signed-patch
staged and installed with the required operation present and granted. The negative
phase then retires that stopped DeviceHandler and reopens the SAME original state
with only the local catalog entry withdrawn. No manifest or production gate changes.
The independent positive phase keeps the operation present and granted, starts the
native counter and proves actual guest execution by a paused single step.
"""
from pathlib import Path
import argparse
import importlib.util
import json
import sys

_spec = importlib.util.spec_from_file_location('native_inputs', Path(__file__).with_name('generate_router2_native_cases.py'))
assert _spec is not None and _spec.loader is not None
native = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(native)
NAME = 'native-start-missing-capability'
GRANT_NAME = 'native-start-missing-required-grant'
CAPABILITY = 'test.echo'
CATALOG = [dict(events=['test.echo'], reads=[], actions=[], exclusive=[])]
_original_manifest = native.manifest

def manifest():
    return dict(_original_manifest(), required_capabilities=[CAPABILITY])


def phases(start_error='unavailable'):
    n = native
    denied = [n.send(n.request(0x40, 'hub.start')), n.error(0x40, start_error),
              *n.status(0x41, 'stopped', 0),
              n.send(n.request(0x42, 'manage.read', dict(path='/data/count', offset=0, limit=64))),
              n.error(0x42, 'not_found'),
              n.send(n.request(0x43, 'hub.receipt', dict(operation_id=n.cid(0x40)))), n.error(0x43, 'not_found'),
              n.send(n.request(0x40, 'hub.start')), n.error(0x40, start_error)]
    capable = [n.send(n.request(0x50, 'hub.start')), n.applied(0x50, 0),
               *n.status(0x51, 'running', 0),
               n.send(n.request(0x52, 'manage.pause')), n.applied(0x52, 0),
               n.send(n.request(0x53, 'manage.step')), n.stepped(0x53, 0),
               *n.read(0x54, '/data/count', '1'),
               *n.read(0x55, '/logs/events.jsonl', n.log_text(1)),
               *n.status(0x56, 'paused', 0)]
    return dict(denied=denied, capable=capable)


def expected(phase, wasm):
    native.manifest = manifest
    # Denied hub.start MUST have no operation/recovery receipt. Pure queries have
    # no durable effects; generate its install-only state from an empty schedule.
    native.schedules = lambda: {NAME: phases()['capable'] if phase == 'capable' else []}
    out = native.expected(NAME, wasm)
    for record in out['records']:
        record['grants'] = [CAPABILITY]
    out.update(phase=phase, required_capability=CAPABILITY, catalog=CATALOG)
    return out


def generate():
    body = dict(name=NAME, peer_role='hub', fixtures=['hub2.' + NAME], timeout_ms=45000,
                description='Actual signed patch/install under capable policy, followed by local catalog withdrawal on a stopped receiver. '
                'hub.start refuses unavailable (current bounded policy-validation error), with exact original WAL and full original SQL '
                'unchanged immediately after each refusal. Independent capable receiver starts native WAMR and executes the counter. '
                'Trusted-local raw router transport, not Kernel sender-policy qualification.',
                steps=phases()['denied'] + phases()['capable'])
    native.base.dump(native.ROOT / 'conformance/hub2' / (NAME + '.json'), body)
    # This original acceptance obligation is not implemented yet. Keep its real
    # wire reproducer separate from the active/qualified inventory; never replace
    # the required permission_denied with the product's observed unavailable.
    grant = phases('permission_denied')
    for step in grant['denied']:
        if step.get('match', {}).get('error.code') == 'permission_denied':
            step['match'].update({'error.message': 'permission_denied', 'error.retryable': False})
    body = dict(name=GRANT_NAME, peer_role='hub', fixtures=['hub2.' + GRANT_NAME], timeout_ms=45000,
                description='PENDING original start-missing-capability acceptance: capable native control FIRST, '
                'then an independently installed stopped receiver with the full catalog and lifecycle grants '
                'but only the manifest-required operation grant withdrawn. Exact nonretryable permission_denied, '
                'unchanged original WAL/full SQL, absent start receipt and no guest execution are required. '
                'Not active qualification until the runtime preserves capability-denial classification.',
                steps=grant['capable'] + grant['denied'])
    native.base.dump(native.ROOT / 'crates/coglet-mock/pending-router2/hub2' / (GRANT_NAME + '.json'), body)


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--expected', choices=['denied', 'capable'])
    p.add_argument('--wasm')
    a = p.parse_args()
    if a.expected:
        if not a.wasm:
            p.error('--expected requires --wasm')
        json.dump(expected(a.expected, Path(a.wasm).read_bytes()), sys.stdout, sort_keys=True)
    else:
        generate()

if __name__ == '__main__':
    main()

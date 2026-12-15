#!/usr/bin/env python3
"""Reproduce router2 patch inputs; signing and hashes use neutral Python/OpenSSL.

This is initial verified staging, not installed activation or qualified building.
The valid ABI/provenance fixture is synthetic; no native Wasm execution is claimed.
"""
from pathlib import Path
import copy
import hashlib
import importlib.util
import json
import subprocess
import tempfile
import sys
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / 'conformance'))
from router2_fixture import compact

ROOT = Path(__file__).resolve().parents[3]
TOOLS = ROOT / 'crates/coglet-runtime/tools/manage-preinstall-conformance.py'
spec = importlib.util.spec_from_file_location('preinstall_inputs', TOOLS)
assert spec is not None and spec.loader is not None
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
wire = module.wire


def dump(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + '\n')


def generate():
    # Intern only large fixture strings. Requests, signatures, hashes, credit and
    # chunk boundaries remain literal; expansion reproduces the exact wire bytes.
    shared = {}

    def intern(value):
        if isinstance(value, str) and len(value) >= 1024:
            key = hashlib.sha256(value.encode()).hexdigest()
            shared[key] = compact(value)
            return {'$router2_patch': key}
        if isinstance(value, list):
            return [intern(v) for v in value]
        if isinstance(value, dict):
            return {k: intern(v) for k, v in value.items()}
        return value

    def compact_dump(path, value):
        dump(path, intern(value))
    with tempfile.TemporaryDirectory(prefix='router2-inputs-') as directory:
        inputs = module.Inputs(directory)
        inputs.files['payload'] = (b'X' * 40000).hex()
        patch = inputs.patch()
        raw = wire.encode(patch)
        original = inputs.request(1, raw)
        device_key = Path(directory) / 'device.der'
        device_key.write_bytes(bytes.fromhex('302e020100300506032b657004220420') + bytes([5])*32)
        public = subprocess.run(['openssl', 'pkey', '-inform', 'DER', '-in', str(device_key), '-pubout', '-outform', 'DER'], check=True, capture_output=True).stdout[12:].hex()
        receipt = dict(operation_id=original['correlation_id'], state='applied', step=0, error=None)
        digest = module.sha(wire.encode({key: original[key] for key in ('method', 'params', 'context')}))
        expected = dict(
            operation=dict(peer=inputs.hub, operation_id=original['correlation_id'], target=inputs.target,
                           digest=digest, request=original, patch_hex=raw.hex(), grant_generation='7',
                           delegation_generation='9', device=public, receipt=receipt),
            audit=dict(peer=inputs.hub, operation_id=original['correlation_id'], target=inputs.target,
                       digest=digest, actor='hub:'+inputs.hub, ticket=None, generation='5',
                       revision=patch['revision'], outcome=receipt, completed_at='1800000000'),
            # Preinstall generation lives in staging; installed watermark stays absent.
            watermark=[],
            staging=dict(hub=inputs.hub, target=inputs.target, generation='5', revision=patch['revision'],
                         files=inputs.files, operation_id=original['correlation_id']))

        def match(value):
            return dict(match=value, within_ms=2000)

        def transfer(request, data, error=None, offset_gap=False):
            correlation = request['correlation_id']
            steps = [dict(send=request), match(dict(type='credit', correlation_id=correlation, bytes=min(65536,len(data))))]
            sent = 0
            allowance = min(65536, len(data))
            while sent < len(data):
                chunk = data[sent:min(allowance, sent+32768)]
                steps.append(dict(send=dict(type='chunk', correlation_id=correlation, offset=sent+(1 if offset_gap else 0), hex=chunk.hex())))
                if offset_gap:
                    steps.append(dict(expect_close=True, within_ms=2000))
                    return steps
                sent += len(chunk)
                if sent == allowance and sent < len(data):
                    allowance = min(len(data), sent+65536)
                    steps.append(match(dict(type='credit',correlation_id=correlation,bytes=allowance)))
            steps.append(dict(send=dict(type='end',correlation_id=correlation)))
            terminal = dict(type='error', correlation_id=correlation, **{'error.code':error}) if error else dict(type='reply',correlation_id=correlation,result=receipt)
            steps.append(dict(expect_close=True, within_ms=2000) if error == 'invalid_argument' else match(terminal))
            return steps

        for name in ['patch-staging-retry', 'patch-hash-mismatch', 'patch-invalid-signature', 'patch-coglet-signer', 'patch-foreign-signer', 'patch-offset-gap', 'receipt-original-scope', 'receipt-unknown', 'receipt-cross-actor']:
            steps = transfer(original, raw)
            if name == 'patch-staging-retry':
                # Exact retained intent, no fresh CAS and no second operation.
                steps += transfer(original, raw)
            elif name.startswith('receipt-'):
                request = dict(method='hub.receipt', target=inputs.target, correlation_id='03'*16,
                               timeout_ms=2000, params=dict(operation_id=('ee'*16 if name == 'receipt-unknown' else original['correlation_id'])),
                               context=dict(actor=(inputs.target if name == 'receipt-cross-actor' else 'hub:'+inputs.hub)))
                terminal = dict(type='reply', correlation_id=request['correlation_id'], result=receipt) if name == 'receipt-original-scope' else {'type':'error','correlation_id':request['correlation_id'],'error':dict(code='not_found',message='not_found',retryable=False)}
                steps += [dict(send=request), match(terminal)]
            else:
                candidate = inputs.patch(6)
                if name == 'patch-invalid-signature':
                    candidate['signature'] = '00'*64
                if name in ('patch-coglet-signer', 'patch-foreign-signer'):
                    seed = 3 if name == 'patch-coglet-signer' else 4
                    key = Path(directory) / 'unauthorized.der'
                    key.write_bytes(bytes.fromhex('302e020100300506032b657004220420') + bytes([seed]) * 32)
                    unsigned = {k: v for k, v in candidate.items() if k != 'signature'}
                    unsigned.update(hub=inputs.hub, coglet=inputs.target)
                    preimage = Path(directory) / 'unauthorized-preimage'
                    preimage.write_bytes(b'coglet/hub/0:manage.patch\n' + wire.encode(unsigned))
                    candidate['signature'] = subprocess.run(['openssl', 'pkeyutl', '-sign', '-rawin', '-inkey', str(key), '-keyform', 'DER', '-in', str(preimage)], check=True, capture_output=True).stdout.hex()
                data = wire.encode(candidate)
                request = inputs.request(2, data)
                if name == 'patch-hash-mismatch':
                    request['params']['sha256'] = '00'*32
                error = 'unauthenticated' if name in ('patch-invalid-signature', 'patch-coglet-signer', 'patch-foreign-signer') else 'invalid_argument'
                steps += transfer(request, data, error, name == 'patch-offset-gap')
                if name in ('patch-coglet-signer', 'patch-foreign-signer'):
                    poll = dict(method='hub.receipt', target=inputs.target, correlation_id='03'*16,
                                timeout_ms=2000, params=dict(operation_id=original['correlation_id']),
                                context=dict(actor='hub:'+inputs.hub))
                    steps += [dict(send=poll), match(dict(type='reply', correlation_id=poll['correlation_id'], result=receipt))]
            compact_dump(ROOT / f'conformance/hub2/{name}.json', dict(name=name, peer_role='hub', fixtures=['hub2.'+name],
                 description='Real runtime preinstall verified staging plus raw transfer/retry; independent original SQL oracle; not activation.', steps=steps))
            expected_case = copy.deepcopy(expected)
            actors = ['hub:'+inputs.hub] + ([inputs.target] if name == 'receipt-cross-actor' else [])
            expected_case['scopes'] = [dict(peer=inputs.hub, actor=actor, ticket='', method=method,
                                          target=inputs.target, expires='1800001000', generation='7')
                                       for actor in sorted(actors) for method in sorted(['manage.patch', 'hub.receipt', 'hub.status'])]
            compact_dump(ROOT / f'crates/coglet-runtime/examples/support/router2-patch-inputs/{name}.json', expected_case)
        dump(ROOT / 'conformance/fixtures/router2-patch.fixture', shared)


if __name__ == '__main__':
    generate()

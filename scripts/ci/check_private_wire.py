#!/usr/bin/env python3
"""Identical neutral private observation cases over actual reference/mock iroh.

The process bridge owns local fixture administration, never request expectations.
Only the language-neutral harness decides outcomes. This finite suite qualifies
read/status observations, not mock guest execution, native/acoustic behavior or
router-local transfer atomicity (covered by the Rust ADR aggregates).
"""
import argparse
import asyncio
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'conformance'))
import wire  # type: ignore[import-not-found]  # neutral harness

NAMES = {
    'private-read-owner-and-unbound-populations',
    'private-status-cannot-launder-observation',
    'private-revoke-correlation-and-reopen',
    'private-transfer-old-history-fenced-new-owner',
    'private-reverse-transfer-no-history-inheritance',
}
DENIAL = {'code': 'permission_denied', 'message': 'permission_denied', 'retryable': False}


def expand(value: Any, variables: dict) -> Any:
    if isinstance(value, str) and value.startswith('$'):
        return variables[value[1:]]
    if isinstance(value, list):
        return [expand(v, variables) for v in value]
    if isinstance(value, dict):
        return {k: expand(v, variables) for k, v in value.items()}
    return value


async def exercise(binary, kind, case, evidence):
    process = await asyncio.create_subprocess_exec(
        str(binary), kind, stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
    assert process.stdin is not None and process.stdout is not None and process.stderr is not None
    stderr = asyncio.create_task(process.stderr.read())
    transcript = []

    async def receive():
        return wire.decode(await asyncio.wait_for(wire.read_frame(process.stdout), 30))

    async def command(value):
        await wire.write_frame(process.stdin, wire.encode(value))
        reply = await receive()
        transcript.append({'send': value, 'received': reply})
        return reply

    try:
        variables = await receive()
        assert variables.pop('ready') is True
        for step in case['steps']:
            if 'control' in step:
                reply = await command(expand(step['control'], variables))
                assert reply == step['expect'], (kind, case['name'], step, reply)
                continue
            request = expand(step['request'], variables)
            reply = await command({'request': request})
            assert reply.get('correlation_id') == request['correlation_id'], reply
            if step['expect'] == 'denied':
                assert reply == {'type': 'error', 'correlation_id': request['correlation_id'],
                                 'error': DENIAL}, (kind, case['name'], step, reply)
            elif step['expect'] == 'owner':
                assert reply['type'] == 'reply' and 'error' not in reply, reply
                if request['method'] in ('manage.read', 'debug.read'):
                    assert reply['result']['text'] == 'private-wire-observation', reply
                    assert reply['result']['eof'] is True, reply
                elif request['method'] == 'hub.status':
                    assert reply['result']['state'] == 'running', reply
                    assert isinstance(reply['result']['step'], int), reply
                else:
                    raise AssertionError('unhandled positive method')
            else:
                raise AssertionError('unrecognized expectation')
        await wire.write_frame(process.stdin, wire.encode({'quit': True}))
        process.stdin.close()
        await process.stdin.wait_closed()
        assert await asyncio.wait_for(process.stdout.read(), 10) == b'', 'trailing output'
        assert await asyncio.wait_for(process.wait(), 10) == 0, 'peer failed after last reply'
        return {'implementation': kind, 'name': case['name'], 'steps': len(case['steps']),
                'status': 'passed', 'skips': 0}
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()
        diagnostics = await stderr
        stem = evidence / (kind + '-' + case['name'])
        stem.with_suffix('.json').write_text(json.dumps(transcript, indent=2) + '\n')
        stem.with_suffix('.stderr.log').write_bytes(diagnostics)


async def main(args):
    path = ROOT / 'conformance/private-observations/cases.json'
    raw = path.read_bytes()
    suite = json.loads(raw)
    assert suite['version'] == 1
    cases = suite['cases']
    assert len(cases) == len(NAMES) and {c['name'] for c in cases} == NAMES
    for c in cases:
        assert any(s.get('expect') == 'owner' for s in c['steps']), c['name']
        assert any(s.get('expect') == 'denied' for s in c['steps']), c['name']
    args.evidence.mkdir(parents=True, exist_ok=True)
    results = []
    for kind in ('reference', 'mock'):
        for case in cases:
            try:
                result = await exercise(args.binary, kind, case, args.evidence)
            except Exception as error:
                print(f"wire case failed: {kind} {case['name']}: {type(error).__name__}",
                      file=sys.stderr, flush=True)
                raise
            results.append(result)
            print(json.dumps(result), flush=True)
    assert len(results) == 2 * len(NAMES)
    for name in NAMES:
        assert {r['implementation'] for r in results if r['name'] == name} == {'reference', 'mock'}
    manifest = {'head': subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip(),
                'dirty': bool(subprocess.check_output(['git', 'status', '--porcelain'], cwd=ROOT, text=True)),
                'suite_sha256': hashlib.sha256(raw).hexdigest(), 'results': results,
                'scope': suite['scope']}
    (args.evidence / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
    print('Paired observation wire: all named cases passed on both implementations; zero skips.')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target')) / 'debug/examples/private_observation_peer')
    parser.add_argument('--evidence', type=Path, default=ROOT / 'target/private-observation-wire')
    asyncio.run(main(parser.parse_args()))

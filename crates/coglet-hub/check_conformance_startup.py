#!/usr/bin/env python3
"""Bounded real-iroh startup-budget regression (Linux, requires a C compiler).

Run after building conformance_peer. Frozen cases, harness and deadlines are
unchanged. A first startup SQLite sync stall is a controlled counterfactual, not
attribution of a historical runner's particular disk/scheduler stall.
"""
import argparse
import asyncio
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'conformance'))
from harness import Peer, registry, report, run_case  # pyright: ignore[reportMissingImports]

MARKER = 'COGLET_CONFORMANCE_READY'


async def relay(peer, hide_ready):
    """Forward actual peer bytes; optionally delay its first real reply."""
    child = await asyncio.create_subprocess_exec(
        peer, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE, cwd=ROOT)
    assert child.stdin is not None and child.stdout is not None and child.stderr is not None
    writer, reader, errors_reader = child.stdin, child.stdout, child.stderr

    async def input_frames():
        while data := await asyncio.to_thread(os.read, sys.stdin.fileno(), 65536):
            writer.write(data)
            await writer.drain()
        writer.close()

    async def replies():
        first = True
        while data := await reader.read(65536):
            if first and not hide_ready:
                await asyncio.sleep(2.3)
                first = False
            sys.stdout.buffer.write(data)
            sys.stdout.buffer.flush()

    async def errors():
        while line := await errors_reader.readline():
            if not hide_ready or line != (MARKER + '\n').encode():
                sys.stderr.buffer.write(line)
                sys.stderr.buffer.flush()

    tasks = [asyncio.create_task(f()) for f in (input_frames, replies, errors)]
    try:
        await asyncio.gather(*tasks)
        return await child.wait()
    finally:
        for task in tasks:
            task.cancel()
        if child.returncode is None:
            child.terminate()
        await child.wait()


async def check(args):
    if not sys.platform.startswith('linux') or not shutil.which('cc'):
        raise RuntimeError('startup regression requires Linux and cc')
    args.output.mkdir(parents=True, exist_ok=True)
    library = args.output.resolve() / 'fixture_startup_sync.so'
    subprocess.run(['cc', '-shared', '-fPIC', '-std=c11', '-Wall', '-Wextra', '-Werror',
                    '-o', str(library), str(Path(__file__).parent / 'tests/fixture_startup_sync.c'),
                    '-ldl', '-pthread'], check=True)
    if os.environ.get('LD_PRELOAD'):
        raise RuntimeError('refusing an existing LD_PRELOAD')
    impl = registry(ROOT / 'crates/coglet-hub/conformance.toml')[0]
    if impl.get('ready_line') != MARKER:
        raise RuntimeError('event-kernel registry must declare readiness')
    case = json.loads((ROOT / 'conformance/hub2/event-batch-dedup.json').read_text())
    results = []
    captured = []
    original_close = Peer.close

    async def close(peer):
        await original_close(peer)
        captured.append(bytes(peer.stderr))

    Peer.close = close
    try:
        for name in ('startup-old', 'startup-ready', 'late-reply', 'missing-ready'):
            entry = dict(impl)
            if name.startswith('startup-'):
                if name == 'startup-old':
                    entry.pop('ready_line')
                # One process-wide first-sync barrier; later enrollment/event
                # persistence is untouched. The helper reports its actual FD.
                os.environ['LD_PRELOAD'] = str(library)
            else:
                entry['command'] = [sys.executable, str(Path(__file__).resolve()),
                                    '--relay', impl['command'][0]]
                if name == 'missing-ready':
                    entry['command'].append('--hide-ready')
            try:
                result = await run_case(entry, 'hub', case)
            finally:
                os.environ.pop('LD_PRELOAD', None)
            results.append(dict(control=name, result=result))
            report(args.output / (name + '.xml'), [result])
            (args.output / (name + '.stderr')).write_bytes(captured[-1])
            if name.startswith('startup-'):
                assert b'kernel.db' in captured[-1], captured[-1]
            if name == 'startup-ready':
                assert b'COGLET_STARTUP_SYNC_STALL end\n' in captured[-1]
                assert captured[-1].index(b'COGLET_STARTUP_SYNC_STALL end\n') < captured[-1].index(MARKER.encode())
            print(json.dumps(results[-1]), flush=True)
    finally:
        Peer.close = original_close
    (args.output / 'summary.json').write_text(json.dumps(results, indent=2) + '\n')
    for item in results:
        name, result = item['control'], item['result']
        if result[4] is not None:
            raise AssertionError(f'{name}: skipped control')
        error = result[3]
        if name == 'startup-ready':
            assert error is None, item
        elif name == 'missing-ready':
            assert error and error.splitlines()[0] == 'TimeoutError: ', item
        else:
            assert 'step 1: TimeoutError' in (error or ''), item
    print('Startup controls: delayed real initialization isolated; late reply and missing readiness fail closed.')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--relay')
    parser.add_argument('--hide-ready', action='store_true')
    args = parser.parse_args()
    if args.relay:
        raise SystemExit(asyncio.run(relay(args.relay, args.hide_ready)))
    if args.output is None:
        parser.error('--output is required')
    asyncio.run(check(args))

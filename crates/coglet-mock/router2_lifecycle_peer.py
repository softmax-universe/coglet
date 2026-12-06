#!/usr/bin/env python3
"""Frame-only diagnostic bridge; lifecycle is executed by actual production code.

No raw request substitution, actor injection, fixture receipts or lifecycle model.
EOF is not success: the exact named Rust test and its SQL/WAL oracles must pass.
Integer-WAT DEV-only fixture, never protected R3 qualification.
"""
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile

from router2_operator_peer import ROOT, read_exact, wait_ready, interrupted
from wire import decode, encode


def bridge(reader, writer, path, root):
    transcript = []
    while prefix := reader.read(4):
        prefix += read_exact(reader, 4 - len(prefix))
        length = struct.unpack('>I', prefix)[0]
        if not 1 <= length <= 1_048_576:
            raise ValueError('operator bridge frame size')
        request = decode(read_exact(reader, length))
        payload = json.dumps(request, separators=(',', ':')).encode()
        if len(payload) > 1_048_576:
            raise ValueError('operator JSON size')
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as connection:
            connection.settimeout(35)
            connection.connect(str(path))
            connection.sendall(struct.pack('>I', len(payload)) + payload)
            with connection.makefile('rb') as incoming:
                size = struct.unpack('>I', read_exact(incoming, 4))[0]
                if not 1 <= size <= 1_048_576:
                    raise ValueError('operator reply size')
                reply = json.loads(read_exact(incoming, size))
                if incoming.read(1):
                    raise ValueError('trailing operator reply')
        transcript.append(dict(request=request, reply=reply))
        (root / 'operator-transcript.json').write_text(json.dumps(transcript))
        encoded = encode(reply)
        writer.write(struct.pack('>I', len(encoded)) + encoded)
        writer.flush()
    if len(transcript) != 4:
        raise ValueError('exactly four actual local-1 exchanges required')
    (root / 'operator-eof').touch()


def executable(test):
    if override := os.environ.get('COGLET_ROUTER2_INSTALLED_EXE'):
        paths = [Path(override)]
    else:
        # Support ordinary Cargo deps and the workspace's per-unit artifact layout.
        paths = sorted([*(ROOT / 'target/debug/deps').glob('router2_installed-*'),
                        *(ROOT / 'target/debug/build/coglet-hub').glob('*/out/router2_installed-*')],
                       key=lambda p: p.stat().st_mtime, reverse=True)
    for path in paths:
        if not path.is_file() or not os.access(path, os.X_OK):
            continue
        result = subprocess.run([str(path), '--list'], capture_output=True, text=True, timeout=10)
        if result.returncode == 0 and f'{test}: test' in result.stdout.splitlines():
            return path.resolve()
    raise ValueError('build actual router2_installed with optimizer-operator, then select its executable')


def main():
    signal.signal(signal.SIGTERM, interrupted)
    implementation = os.environ['COGLET_FIXTURE_IMPLEMENTATION']
    if implementation not in ('reference', 'mock'):
        raise ValueError('unknown implementation')
    test = f'wave2a::{implementation}_sender_lifecycle_deploy_stop_status'
    exe = executable(test)
    root = Path(tempfile.mkdtemp(prefix='router2-lifecycle-'))
    child = None
    success = False
    try:
        with (root / 'child.log').open('wb') as log:
            child = subprocess.Popen([str(exe), '--exact', test, '--nocapture'],
                env={**os.environ, 'COGLET_ROUTER2_INSTALLED_CHILD':test,
                     'COGLET_ROUTER2_INSTALLED_ROOT':str(root), 'COGLET_ROUTER2_OPERATOR_WIRE':'1'},
                stdout=log, stderr=log, start_new_session=True)
            path = wait_ready(child, root, timeout=20)
            print('COGLET_ROUTER_READY', file=sys.stderr, flush=True)
            bridge(sys.stdin.buffer, sys.stdout.buffer, path, root)
            status = child.wait(timeout=30)
            output = (root / 'child.log').read_text()
            if status or f'test {test} ... ok' not in output.splitlines():
                raise RuntimeError(f'actual lifecycle/oracles failed: exit={status}\n{output}')
            proof = json.loads((root / 'lifecycle-proof.json').read_text())
            if proof['guest_steps'] != 0 or len(proof['callbacks']) != 8:
                raise ValueError('missing completed lifecycle proof')
            if target := os.environ.get('COGLET_ROUTER2_LIFECYCLE_DIR'):
                target = Path(target) / implementation
                target.mkdir(parents=True, exist_ok=True)
                for name in ('child.log', 'operator-transcript.json', 'lifecycle-proof.json'):
                    shutil.copyfile(root / name, target / name)
            success = True
    finally:
        if child is not None and child.poll() is None:
            try:
                os.killpg(child.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            child.wait()
        if success:
            shutil.rmtree(root)
        else:
            marker = root / 'router-root.txt'
            if marker.exists() and (router := Path(marker.read_text())).exists():
                shutil.move(str(router), root / 'router-original')
            print(f'lifecycle fixture failed; original root retained: {root}', file=sys.stderr)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())

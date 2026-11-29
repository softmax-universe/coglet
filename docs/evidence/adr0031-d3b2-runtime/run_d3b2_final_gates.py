"""Serial, exact-source qualification; retain failures, never poll children."""
import datetime
import json
import os
from pathlib import Path
import subprocess

root = Path(__file__).parent
repo = root / 'repo'
output = root / 'd3b2-final-gates'
output.mkdir(exist_ok=True)
expected = 'afb319b5d7b0f84bd30d2f11c64a49434cf1507c'
env = os.environ.copy()
env.update(CARGO_INCREMENTAL='0', CARGO_PROFILE_DEV_DEBUG='0', CARGO_PROFILE_TEST_DEBUG='0', RUST_TEST_THREADS='1')
commands = [
    ('native-package', 7200, ['cargo', 'test', '--locked', '-j2', '-p', 'coglet-runtime', '--features', 'native-engine', '--', '--test-threads=1']),
    ('transforms', 1200, ['cargo', 'build', '--locked', '-j2', '-p', 'coglet-transform', '--bins']),
    ('proto-consumers', 1200, ['cargo', 'test', '--locked', '-j2', '-p', 'coglet-proto', '-p', 'coglet-hub', '-p', 'coglet-cli', '-p', 'coglet-mock', '--', '--test-threads=1']),
    ('clippy', 1200, ['cargo', 'clippy', '--locked', '-j2', '-p', 'coglet-proto', '-p', 'coglet-runtime', '-p', 'coglet-hub', '-p', 'coglet-cli', '-p', 'coglet-mock', '--all-targets', '--', '-D', 'warnings']),
    ('clippy-native', 1200, ['cargo', 'clippy', '--locked', '-j2', '-p', 'coglet-runtime', '--features', 'native-engine', '--all-targets', '--', '-D', 'warnings']),
    ('peer-build', 1200, ['cargo', 'build', '--locked', '-j2', '-p', 'coglet-runtime', '--example', 'manage_preinstall_peer']),
    ('common', 1200, ['python3', 'crates/coglet-runtime/tools/manage-preinstall-conformance.py', '--installed', '--tail', '--scratch', str(output/'common-scratch'), '--output', str(output/'common.json')]),
    ('fmt', 180, ['cargo', 'fmt', '--all', '--', '--check']),
    ('diff', 180, ['git', 'diff', '--check']),
]
(output/'common-scratch').mkdir(exist_ok=True)
rows = []
for name, timeout, cmd in commands:
    if subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=repo, text=True).strip() != expected:
        raise SystemExit('Head changed; no stale-source gates allowed')
    if subprocess.check_output(['git', 'status', '--porcelain'], cwd=repo, text=True).strip():
        raise SystemExit('Source dirty; no ambiguous gates allowed')
    start = datetime.datetime.now(datetime.timezone.utc).isoformat()
    print(name, 'START', start, flush=True)
    (output/'active.json').write_text(json.dumps(dict(name=name, cmd=cmd, start=start, head=expected), indent=2)+'\n')
    with (output/(name+'.log')).open('w') as log:
        try:
            code = subprocess.run(cmd, cwd=repo, env=env, stdout=log, stderr=subprocess.STDOUT, timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            code = 124
    row = dict(name=name, cmd=cmd, start=start, end=datetime.datetime.now(datetime.timezone.utc).isoformat(), exit=code, head=expected)
    rows.append(row)
    (output/'status.json').write_text(json.dumps(rows, indent=2)+'\n')
    print(name, 'EXIT', code, flush=True)
    if code:
        raise SystemExit(code)
(output/'active.json').unlink()
print('All serial D3b2 gates joined successfully', flush=True)

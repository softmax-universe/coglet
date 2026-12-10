import hashlib
import json
import os
from pathlib import Path
import subprocess

root = Path(__file__).resolve().parent.parent
out = root / 'verification'
scratch = out / 'scratch'
fd = os.open(scratch, os.O_RDONLY | os.O_DIRECTORY)
env = os.environ.copy()
# Absolute short alias to the SAME fixture-owned directory; no system temp data.
env['TMPDIR'] = f'/proc/self/fd/{fd}'
commands = [
    ('subsystem-short-tmp', ['cargo', 'test', '--locked', '-p', 'coglet-types', '-p', 'coglet-fs', '-p', 'coglet-runtime', '--lib']),
    ('report-tests', ['python3', '-m', 'unittest', 'discover', '-s', 'tools/step-cost', '-p', 'test_report.py', '-v']),
    ('report', ['python3', 'tools/step-cost/report.py', str(out / 'samples.jsonl'), '--json', '--expected-steps', '100']),
]
try:
    for name, cmd in commands:
        with (out / f'{name}.stdout').open('w') as stdout, (out / f'{name}.stderr').open('w') as stderr:
            result = subprocess.run(cmd, cwd=root, env=env, pass_fds=(fd,), stdout=stdout, stderr=stderr, timeout=1000)
        print(name, 'exit', result.returncode, flush=True)
        if result.returncode:
            raise SystemExit(result.returncode)
finally:
    os.close(fd)
samples = [json.loads(s) for s in (out / 'samples.jsonl').read_text().splitlines()]
receipt = json.loads((out / 'samples.jsonl.custody.json').read_text())
assert len(samples) == 120
assert [s['sample_index'] for s in samples] == list(range(120))
assert sum(s['warmup'] for s in samples) == 20
assert [s['state_hash'] for s in samples] == receipt['native_replay_hashes']
assert len(set(s['state_hash'] for s in samples)) == 120
assert receipt['samples_sha256'] == hashlib.sha256((out / 'samples.jsonl').read_bytes()).hexdigest()
assert receipt['committed_steps'] == receipt['recorded_effects'] == 120
assert receipt['durable_reopen'] is True
assert receipt['final_state_hash'] == samples[-1]['state_hash']
print('All acceptance commands and raw sample/custody agreement passed.', flush=True)

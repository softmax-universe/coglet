import hashlib
import json
import os
from pathlib import Path
import subprocess

root = Path(__file__).resolve().parent.parent
out = root / 'verification'
env = os.environ.copy()
env['TMPDIR'] = str(out / 'scratch')
Path(env['TMPDIR']).mkdir(exist_ok=True)
commands = [
    ('example-tests', ['cargo', 'test', '--locked', '-p', 'coglet-runtime', '--features', 'native-engine', '--example', 'step_cost_probe']),
    ('native-smoke', ['cargo', 'run', '--locked', '-p', 'coglet-runtime', '--features', 'native-engine', '--example', 'step_cost_probe', '--', '--out', str(out / 'samples.jsonl'), '--warmup', '20', '--steps', '100', '--rate-hz', '10']),
    ('structure', ['python3', 'scripts/check_structure.py']),
    ('subsystem-tests', ['cargo', 'test', '--locked', '-p', 'coglet-types', '-p', 'coglet-fs', '-p', 'coglet-runtime', '--lib']),
    ('report-tests', ['python3', '-m', 'unittest', 'discover', '-s', 'tools/step-cost', '-p', 'test_report.py', '-v']),
    ('report', ['python3', 'tools/step-cost/report.py', str(out / 'samples.jsonl'), '--json', '--expected-steps', '100']),
]
for name, cmd in commands:
    with (out / f'{name}.stdout').open('w') as stdout, (out / f'{name}.stderr').open('w') as stderr:
        result = subprocess.run(cmd, cwd=root, env=env, stdout=stdout, stderr=stderr, timeout=1000)
    print(name, 'exit', result.returncode, flush=True)
    if result.returncode:
        raise SystemExit(result.returncode)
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

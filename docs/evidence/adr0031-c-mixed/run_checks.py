import datetime
import json
import pathlib
import subprocess
import sys

root = pathlib.Path(__file__).resolve().parent / 'repo'
out = root / 'docs/evidence/adr0031-c-mixed'
out.mkdir(parents=True, exist_ok=True)
commands = [
    ['cargo', 'fmt', '--all', '--check'],
    ['cargo', 'test', '--locked', '-j2', '-p', 'coglet-runtime', '--lib', '--', '--test-threads=1'],
    ['cargo', 'test', '--locked', '-j2', '-p', 'coglet-runtime', '--features', 'native-engine', '--lib', '--', '--test-threads=1'],
    ['cargo', 'clippy', '--locked', '-j2', '-p', 'coglet-runtime', '--all-targets', '--', '-D', 'warnings'],
    ['cargo', 'clippy', '--locked', '-j2', '-p', 'coglet-runtime', '--features', 'native-engine', '--all-targets', '--', '-D', 'warnings'],
]
names = ['fmt', 'default-lib', 'native-lib', 'default-clippy', 'native-clippy']
results = []
for name, command in zip(names, commands):
    start = datetime.datetime.now(datetime.timezone.utc).isoformat()
    print(name, start, flush=True)
    with (out / (name + '.log')).open('w') as log:
        result = subprocess.run(command, cwd=root, stdout=log, stderr=subprocess.STDOUT, timeout=600)
    row = dict(name=name, command=command, start=start, end=datetime.datetime.now(datetime.timezone.utc).isoformat(), exit=result.returncode)
    results.append(row)
    (out / 'status.json').write_text(json.dumps(results, indent=2) + '\n')
    print(row, flush=True)
    if result.returncode:
        print((out / (name + '.log')).read_text()[-12000:])
        sys.exit(result.returncode)

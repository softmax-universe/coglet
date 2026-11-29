import datetime
import json
import os
import pathlib
import subprocess

root = pathlib.Path(__file__).resolve().parent / 'repo'
target = root.parent / 'mixed-clean-final-target'
assert not target.exists(), 'qualification target must start empty'
out = root / 'docs/evidence/adr0031-c-mixed'
out.mkdir(parents=True, exist_ok=True)
env = dict(os.environ, CARGO_TARGET_DIR=str(target))
command = ['cargo','test','--offline','--locked','-j2','-p','coglet-runtime','--lib','code_recovery::tests','--','--test-threads=1']
row = dict(command=command, target=str(target), initially_absent=True, start=datetime.datetime.now(datetime.timezone.utc).isoformat())
with (out/'empty-target.log').open('w') as log:
    result = subprocess.run(command,cwd=root,env=env,stdout=log,stderr=subprocess.STDOUT,timeout=1800)
row.update(exit=result.returncode,end=datetime.datetime.now(datetime.timezone.utc).isoformat())
(out/'empty-target-status.json').write_text(json.dumps(row,indent=2)+'\n')
print(json.dumps(row),flush=True)
if result.returncode:
    print((out/'empty-target.log').read_text()[-15000:])
raise SystemExit(result.returncode)

import datetime,json,subprocess,hashlib,tomllib
from pathlib import Path
root=Path(__file__).parent; repo=root/'repo'; rows=[]
locks=subprocess.check_output(['git','ls-files','*Cargo.lock','Cargo.lock'],cwd=repo,text=True).splitlines()
for lock in locks:
    data=tomllib.loads((repo/lock).read_text())
    if not any(p['name'] in ['coglet-runtime','coglet-unforged-proof'] for p in data['package']): continue
    cmd=['cargo','metadata','--manifest-path',str(repo/Path(lock).with_name('Cargo.toml')),'--locked','--offline','--format-version','1']
    start=datetime.datetime.now(datetime.timezone.utc).isoformat()
    result=subprocess.run(cmd,cwd=repo,capture_output=True,text=True)
    assert result.returncode==0,(lock,result.stderr)
    meta=json.loads(result.stdout)
    assert not any(d['name']=='coglet-types-hub0' for p in meta['packages'] for d in p['dependencies'])
    rows.append(dict(lock=lock,command=cmd,start=start,end=datetime.datetime.now(datetime.timezone.utc).isoformat(),exit=result.returncode,packages=len(meta['packages']),nodes=len(meta['resolve']['nodes']),stdout_sha256=hashlib.sha256(result.stdout.encode()).hexdigest()))
assert len(locks)==20 and len(rows)==6
out=repo/'docs/evidence/adr0031-d3b2-runtime'
(out/'locked-metadata.json').write_text(json.dumps(dict(lock_inventory=len(locks),head=subprocess.check_output(['git','rev-parse','HEAD'],cwd=repo,text=True).strip(),closures=rows),indent=2)+'\n')
print('20 tracked locks; 6 full locked/offline closures PASS')

import subprocess,json,datetime,hashlib,tomllib
from pathlib import Path
r=Path(__file__).parent/'repo'; out=Path(__file__).parent/'d3b-locks';out.mkdir(exist_ok=True)
locks=subprocess.check_output(['git','ls-files','*Cargo.lock','Cargo.lock'],cwd=r,text=True).splitlines()
results=[];census=[]
for lock in locks:
 data=tomllib.loads((r/lock).read_text()); affected=any(p['name']=='coglet-db' for p in data['package'])
 census.append(dict(path=lock,affected=affected))
 if not affected:continue
 manifest=r/str(Path(lock).with_name('Cargo.toml'))
 entry=dict(path=lock,steps=[])
 for locked in [False,True]:
  cmd=['cargo','metadata','--manifest-path',str(manifest),'--offline','--format-version','1']+(['--locked'] if locked else [])
  start=datetime.datetime.now(datetime.timezone.utc).isoformat()
  p=subprocess.run(cmd,cwd=r,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
  step=dict(command=cmd,start=start,end=datetime.datetime.now(datetime.timezone.utc).isoformat(),exit=p.returncode,stderr=p.stderr,stdout_sha256=hashlib.sha256(p.stdout.encode()).hexdigest())
  if p.returncode==0:
   meta=json.loads(p.stdout); db=[x for x in meta['packages'] if x['name']=='coglet-db'];assert len(db)==1
   assert not any(d['name']=='coglet-types-hub0' for d in db[0]['dependencies'])
   step.update(packages=len(meta['packages']),nodes=len(meta['resolve']['nodes']))
  entry['steps'].append(step)
  print(lock,locked,p.returncode,p.stderr,flush=True)
  if p.returncode:break
 results.append(entry)
 (out/'status.json').write_text(json.dumps(results,indent=2)+'\n')
(out/'census.json').write_text(json.dumps(census,indent=2)+'\n')
assert len(locks)==20,len(locks)
assert all(len(x['steps'])==2 and all(y['exit']==0 for y in x['steps']) for x in results)
print('PASSED',len(results),'affected full closures; inventory',len(locks),flush=True)

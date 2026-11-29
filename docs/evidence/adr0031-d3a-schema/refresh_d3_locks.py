import subprocess,json,datetime,hashlib
from pathlib import Path
r=Path('repo'); out=Path('d3-locks');out.mkdir(exist_ok=True)
items=json.loads(Path('d3-lock-census.json').read_text()); results=[]
for item in items:
 if not item['affected']:continue
 manifest=r/str(Path(item['path']).with_name('Cargo.toml'))
 label=item['path'].replace('/','_'); entry={'path':item['path'],'steps':[]}
 for locked in [False,True]:
  cmd=['cargo','metadata','--manifest-path',str(manifest),'--offline','--format-version','1']+(['--locked'] if locked else [])
  start=datetime.datetime.now(datetime.timezone.utc).isoformat()
  with (out/(label+('-locked' if locked else '-refresh')+'.json')).open('w') as f:
   p=subprocess.run(cmd,stdout=f,stderr=subprocess.PIPE,text=True)
  entry['steps'].append({'command':cmd,'start':start,'end':datetime.datetime.now(datetime.timezone.utc).isoformat(),'exit':p.returncode,'stderr':p.stderr})
  print(item['path'],locked,p.returncode,p.stderr,flush=True)
  if p.returncode: break
 results.append(entry);(out/'status.json').write_text(json.dumps(results,indent=2)+'\n')

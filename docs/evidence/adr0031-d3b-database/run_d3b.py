import subprocess,json,datetime,hashlib,re,socket,os
from pathlib import Path
root=Path(__file__).parent/'repo'; out=Path(__file__).parent/'d3b-final'; out.mkdir(exist_ok=True)
checks=[('db',['cargo','test','--locked','-j2','-p','coglet-db','--no-fail-fast']),('runtime-default',['cargo','test','--locked','-j2','-p','coglet-runtime','--lib']),('runtime-native',['cargo','test','--locked','-j2','-p','coglet-runtime','--lib','--features','native-engine']),('runtime-db',['cargo','test','--locked','-j2','-p','coglet-runtime','--test','database_archive','--test','database_service','--test','state_hash','--no-fail-fast']),('runtime-db-native',['cargo','test','--locked','-j2','-p','coglet-runtime','--features','native-engine','--test','database_archive','--test','database_service','--test','state_hash','--no-fail-fast']),('clippy',['cargo','clippy','--locked','-j2','-p','coglet-db','-p','coglet-runtime','--all-targets','--','-D','warnings']),('clippy-native',['cargo','clippy','--locked','-j2','-p','coglet-runtime','--features','native-engine','--all-targets','--','-D','warnings']),('fmt',['cargo','fmt','--all','--','--check']),('diff',['git','diff','--check'])]
env=dict(os.environ,RUST_TEST_THREADS='1'); results=[]
for name,cmd in checks:
 t=datetime.datetime.now(datetime.timezone.utc).isoformat(); print(t,name,flush=True)
 with (out/(name+'.log')).open('w') as f:
  p=subprocess.run(cmd,cwd=root,env=env,stdout=f,stderr=subprocess.STDOUT)
 text=(out/(name+'.log')).read_text()
 summaries=[dict(zip(['passed','failed','ignored','filtered'],map(int,m))) for m in re.findall(r'test result: .*? (\d+) passed; (\d+) failed; (\d+) ignored; \d+ measured; (\d+) filtered out;',text)]
 results.append(dict(name=name,command=cmd,start=t,end=datetime.datetime.now(datetime.timezone.utc).isoformat(),exit=p.returncode,sha=subprocess.check_output(['git','rev-parse','HEAD'],cwd=root,text=True).strip(),host=socket.gethostname(),summaries=summaries,log_sha256=hashlib.sha256(text.encode()).hexdigest()))
 (out/'status.json').write_text(json.dumps(results,indent=2)+'\n')
 print(name,p.returncode,flush=True)
 if p.returncode:break

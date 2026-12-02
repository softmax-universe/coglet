import os, pathlib, subprocess, json, datetime, re, hashlib, sys
root=pathlib.Path(__file__).parent
repo=root/'repo'
out=root/'d5c2b2-final-gates'
out.mkdir(exist_ok=True)
commands=[
 ('proto-package',['cargo','test','--locked','-j2','-p','coglet-proto']),
 ('runtime-lib-default',['cargo','test','--locked','-j2','-p','coglet-runtime','--lib']),
 ('runtime-lib-native',['cargo','test','--locked','-j2','-p','coglet-runtime','--features','native-engine','--lib','--','--test-threads=1']),
 ('native-daemon-tail',['cargo','test','--locked','-j2','-p','coglet-runtime','--features','native-engine','--test','manage_tail_daemon','--','--test-threads=1']),
 ('clippy-default',['cargo','clippy','--locked','-j2','-p','coglet-proto','-p','coglet-runtime','--all-targets','--','-D','warnings']),
 ('clippy-native',['cargo','clippy','--locked','-j2','-p','coglet-proto','-p','coglet-runtime','--features','coglet-runtime/native-engine','--all-targets','--','-D','warnings']),
 ('fmt',['cargo','fmt','--all','--','--check']),
 ('diff',['git','diff','--check'])]
env=os.environ.copy();env.update(CARGO_INCREMENTAL='0',CARGO_PROFILE_DEV_DEBUG='0',CARGO_PROFILE_TEST_DEBUG='0')
status={'host':os.uname().nodename,'source':subprocess.check_output(['git','rev-parse','HEAD'],cwd=repo,text=True).strip(),'gates':[]}
for name,cmd in commands:
 started=datetime.datetime.now(datetime.timezone.utc).isoformat()
 print('START',name,started,flush=True)
 log=out/(name+'.log')
 try:
  with log.open('wb') as f:
   p=subprocess.run(cmd,cwd=repo,env=env,stdout=f,stderr=subprocess.STDOUT,timeout=590)
  code=p.returncode
 except subprocess.TimeoutExpired:
  code=124
 text=log.read_text(errors='replace')
 counts=[{'passed':int(a),'failed':int(b),'ignored':int(c),'filtered':int(d)} for a,b,c,d in re.findall(r'test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; \d+ measured; (\d+) filtered out;',text)]
 row={'name':name,'command':cmd,'started_at':started,'ended_at':datetime.datetime.now(datetime.timezone.utc).isoformat(),'exit':code,'sha256':hashlib.sha256(log.read_bytes()).hexdigest(),'log':log.name,'summaries':counts}
 status['gates'].append(row)
 (out/'status.json').write_text(json.dumps(status,indent=2)+'\n')
 print('END',name,code,counts,flush=True)
 if code:sys.exit(code)

import datetime, hashlib, json, os, pathlib, re, socket, subprocess, sys, time
root=pathlib.Path(__file__).resolve().parent
repo=root/'repo'
out=root/'c2-custody'/'fixed-gates'
out.mkdir(parents=True,exist_ok=True)
sha=subprocess.check_output(['git','rev-parse','HEAD'],cwd=repo,text=True).strip()
if sha!='49d8dddf87492165345e212bb6cf908674e726f4': raise SystemExit('unexpected source')
if subprocess.check_output(['git','status','--porcelain'],cwd=repo,text=True).strip(): raise SystemExit('source dirty')
base=['cargo','test','--locked','-j2']
gates=[
 ('proto',base+['-p','coglet-proto']),
 ('runtime-lib-default',base+['-p','coglet-runtime','--lib']),
 ('runtime-lib-native',base+['-p','coglet-runtime','--features','native-engine','--lib','--','--test-threads=1']),
 ('wire-lifetime-default',base+['-p','coglet-runtime','--test','device_lifecycle','generation_lifetime']),
 ('wire-lifetime-native',base+['-p','coglet-runtime','--features','native-engine','--test','device_lifecycle','generation_lifetime']),
 ('daemon-installed-default',base+['-p','coglet-runtime','--test','device_lifecycle','installed_push_crash_reconciles_exactly_once']),
 ('daemon-installed-native',base+['-p','coglet-runtime','--features','native-engine','--test','device_lifecycle','installed_push_crash_reconciles_exactly_once']),
 ('clippy-default',['cargo','clippy','--locked','-j2','-p','coglet-proto','-p','coglet-runtime','--all-targets','--','-D','warnings']),
 ('clippy-native',['cargo','clippy','--locked','-j2','-p','coglet-runtime','--features','native-engine','--all-targets','--','-D','warnings']),
 ('fmt',['cargo','fmt','--all','--check']),
 ('diff',['git','diff','--check']),
]
status={'source':sha,'host':socket.gethostname(),'pid':os.getpid(),'gates':[]}
env=dict(os.environ,CARGO_INCREMENTAL='0',CARGO_PROFILE_DEV_DEBUG='0',CARGO_PROFILE_TEST_DEBUG='0')
for name,command in gates:
 entry={'name':name,'command':command,'start':datetime.datetime.now(datetime.timezone.utc).isoformat()}
 (out/'active.json').write_text(json.dumps(entry,indent=2))
 with (out/(name+'.log')).open('w') as log:
  log.write(json.dumps({'source':sha,'host':status['host'],**entry})+'\n');log.flush()
  try:
   completed=subprocess.run(command,cwd=repo,stdout=log,stderr=subprocess.STDOUT,timeout=1800,env=env)
   code=completed.returncode
  except subprocess.TimeoutExpired: code=124
 entry.update(exit=code,end=datetime.datetime.now(datetime.timezone.utc).isoformat())
 data=(out/(name+'.log')).read_bytes()
 entry['sha256']=hashlib.sha256(data).hexdigest()
 entry['summaries']=[dict(zip(['passed','failed','ignored','measured','filtered'],map(int,m))) for m in re.findall(rb'test result: .*? (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out',data)]
 status['gates'].append(entry)
 (out/'status.json').write_text(json.dumps(status,indent=2))
 print(name,code,entry['summaries'],flush=True)
 if code: raise SystemExit(code)
status['complete']=True
(out/'status.json').write_text(json.dumps(status,indent=2))
(out/'active.json').unlink()

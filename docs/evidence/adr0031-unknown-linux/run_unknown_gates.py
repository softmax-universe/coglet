import datetime,hashlib,json,os,pathlib,re,socket,subprocess
root=pathlib.Path(__file__).resolve().parent; repo=root/'repo'; out=root/'unknown-linux/fixed-gates'; out.mkdir(parents=True,exist_ok=True)
sha=subprocess.check_output(['git','rev-parse','HEAD'],cwd=repo,text=True).strip()
assert sha=='d513a724f52a39d73ab514a2c6564ffb950bc0f0'
assert not subprocess.check_output(['git','status','--porcelain'],cwd=repo,text=True).strip()
base=['cargo','test','--locked','-j2']
gates=[('proto',base+['-p','coglet-proto']),('runtime-lib-default',base+['-p','coglet-runtime','--lib']),('runtime-lib-native',base+['-p','coglet-runtime','--features','native-engine','--lib','--','--test-threads=1']),('clippy-default',['cargo','clippy','--locked','-j2','-p','coglet-proto','-p','coglet-runtime','--all-targets','--','-D','warnings']),('clippy-native',['cargo','clippy','--locked','-j2','-p','coglet-runtime','--features','native-engine','--all-targets','--','-D','warnings']),('fmt',['cargo','fmt','--all','--check']),('diff',['git','diff','--check'])]
status={'source':sha,'host':socket.gethostname(),'pid':os.getpid(),'gates':[]}
for name,command in gates:
 entry={'name':name,'command':command,'start':datetime.datetime.now(datetime.timezone.utc).isoformat()}
 (out/'active.json').write_text(json.dumps(entry,indent=2))
 with (out/(name+'.log')).open('w') as log:
  log.write(json.dumps({'source':sha,'host':status['host'],**entry})+'\n');log.flush()
  try: code=subprocess.run(command,cwd=repo,stdout=log,stderr=subprocess.STDOUT,timeout=1800).returncode
  except subprocess.TimeoutExpired: code=124
 entry.update(exit=code,end=datetime.datetime.now(datetime.timezone.utc).isoformat())
 data=(out/(name+'.log')).read_bytes();entry['sha256']=hashlib.sha256(data).hexdigest()
 entry['summaries']=[dict(zip(['passed','failed','ignored','measured','filtered'],map(int,m))) for m in re.findall(rb'test result: .*? (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out',data)]
 status['gates'].append(entry);(out/'status.json').write_text(json.dumps(status,indent=2));print(name,code,flush=True)
 if code: raise SystemExit(code)
status['complete']=True;(out/'status.json').write_text(json.dumps(status,indent=2));(out/'active.json').unlink()

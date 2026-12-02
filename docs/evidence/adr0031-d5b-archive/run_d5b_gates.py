import subprocess, json, datetime, os, re, sys, tomllib, hashlib
from pathlib import Path
root=Path(__file__).parent; repo=root/'repo'; out=root/'d5b-gates'; out.mkdir(exist_ok=True)
head=subprocess.check_output(['git','rev-parse','HEAD'],cwd=repo,text=True).strip()
assert head=='434f6a13974645a613a01606c7aafca70dda9bf5'
env=dict(os.environ,CARGO_INCREMENTAL='0',CARGO_PROFILE_DEV_DEBUG='0',CARGO_PROFILE_TEST_DEBUG='0',RUST_TEST_THREADS='1')
commands=[
('proto-package',['cargo','test','--locked','-j2','-p','coglet-proto']),
('runtime-lib-default',['cargo','test','--locked','-j2','-p','coglet-runtime','--lib']),
('runtime-lib-native',['cargo','test','--locked','-j2','-p','coglet-runtime','--features','native-engine','--lib','--','--test-threads=1']),
('archive-inputs-default',['cargo','test','--locked','-j2','-p','coglet-runtime','--test','retained_archive','--test','receiver_harness_inputs']),
('archive-inputs-native',['cargo','test','--locked','-j2','-p','coglet-runtime','--features','native-engine','--test','retained_archive','--test','receiver_harness_inputs']),
('receipt-wire-default',['cargo','test','--locked','-j2','-p','coglet-runtime','--test','device_lifecycle','retired_receipt::']),
('receipt-wire-native',['cargo','test','--locked','-j2','-p','coglet-runtime','--features','native-engine','--test','device_lifecycle','retired_receipt::']),
('producer-native',['cargo','test','--locked','-j2','-p','coglet-runtime','--features','native-engine','--test','device_lifecycle','all_five_daemon_methods_return_shared_schema_conforming_results']),
('clippy-default',['cargo','clippy','--locked','-j2','-p','coglet-proto','-p','coglet-runtime','--all-targets','--','-D','warnings']),
('clippy-native',['cargo','clippy','--locked','-j2','-p','coglet-runtime','--features','native-engine','--all-targets','--','-D','warnings']),
('embedded-check',['cargo','check','--locked','-j2','-p','coglet-runtime','--no-default-features']),
('fmt',['cargo','fmt','--all','--','--check']),
('diff',['git','diff','--check'])]
rows=[]
for name,cmd in commands:
 assert subprocess.check_output(['git','rev-parse','HEAD'],cwd=repo,text=True).strip()==head
 assert not subprocess.check_output(['git','status','--porcelain'],cwd=repo,text=True).strip()
 row=dict(name=name,command=cmd,head=head,host=os.uname().nodename,start=datetime.datetime.now(datetime.timezone.utc).isoformat())
 (out/'active.json').write_text(json.dumps(row,indent=2))
 with (out/(name+'.log')).open('w') as log:
  try: p=subprocess.run(cmd,cwd=repo,env=env,stdout=log,stderr=subprocess.STDOUT,timeout=1800); code=p.returncode
  except subprocess.TimeoutExpired: code=124
 row.update(exit=code,end=datetime.datetime.now(datetime.timezone.utc).isoformat())
 text=(out/(name+'.log')).read_text(); row['summaries']=re.findall(r'test result: .*',text)
 rows.append(row); (out/'status.json').write_text(json.dumps(rows,indent=2)+'\n')
 print(name,code,row['summaries'],flush=True)
 if code: sys.exit(code)
locks=subprocess.check_output(['git','ls-files','*Cargo.lock','Cargo.lock'],cwd=repo,text=True).splitlines(); closures=[]
for lock in locks:
 data=tomllib.loads((repo/lock).read_text())
 if not any(p['name'] in ['coglet-runtime','coglet-unforged-proof'] for p in data['package']): continue
 cmd=['cargo','metadata','--manifest-path',str(repo/Path(lock).with_name('Cargo.toml')),'--locked','--offline','--format-version','1']
 start=datetime.datetime.now(datetime.timezone.utc).isoformat(); p=subprocess.run(cmd,cwd=repo,capture_output=True,text=True)
 assert p.returncode==0,(lock,p.stderr)
 meta=json.loads(p.stdout)
 assert not any(d['name']=='coglet-types-hub0' for pkg in meta['packages'] for d in pkg['dependencies'])
 closures.append(dict(lock=lock,command=cmd,start=start,end=datetime.datetime.now(datetime.timezone.utc).isoformat(),exit=0,packages=len(meta['packages']),nodes=len(meta['resolve']['nodes']),stdout_sha256=hashlib.sha256(p.stdout.encode()).hexdigest()))
(out/'locked-metadata.json').write_text(json.dumps(dict(head=head,tracked_locks=locks,closures=closures),indent=2)+'\n')
print('CLOSURES',len(closures),'locks',len(locks),flush=True)
(out/'active.json').unlink()

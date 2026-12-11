from pathlib import Path
import sys,json,hashlib,subprocess,os,struct
b=Path('/Users/daveey/Library/Caches/hermes-coglet-fixtures');base=b/'t_cc96fd8e87c24fe4';r=b/'cc96-r12'
sys.path.insert(0,str(base/'source/conformance'));from wire import decode
raw=(r/'runtime.wal').read_bytes();off=0;rows=[]
while off<len(raw):
 n=int.from_bytes(raw[off:off+4],'big');off+=4;rows.append(decode(raw[off:off+n]));off+=n
unresolved=None;commits=[];refusals=[];last_time=None
for d in rows:
 rt=d.get('state',{}).get('runtime',{})
 if rt:unresolved=rt.get('unresolved_attempt');last_time=rt.get('time')
 delta=d.get('state_delta_v1',{}).get('runtime',{})
 if isinstance(delta,dict):
  if 'unresolved_attempt' in delta:
   v=delta['unresolved_attempt'];assert isinstance(v,list) and len(v)==1;unresolved=v[0]
  if 'time' in delta:last_time=delta['time'][0]
 j=d.get('journal')
 if isinstance(j,dict):
  commits.append({'step':j.get('step'),'status':j.get('status'),'failure':j.get('failure'),'usage':j.get('usage')})
  for a in j.get('actions',[]):
   if a.get('capability')=='speech.work_result':
    v=a['args'];refusals.append({'status':v.get('status'),'code':v.get('value',{}).get('code')})
processes=subprocess.check_output(['ps','-axo','pid=,comm='],text=True)
receiver=[l for l in processes.splitlines() if any(k in l.lower() for k in ['retainedreceiver','coglet-router-receiver'])]
receipt={'schema':'mini-first-entry-diagnostic/v1','runtime':str(r),'native_commits':commits,'first_work_results':refusals,'final_unresolved_attempt':unresolved is not None,'last_runtime_time':last_time,'wal_frames':len(rows),'wal_sha256':hashlib.sha256(raw).hexdigest(),'signed_proof_sha256':hashlib.sha256((base/'stock-run12.json').read_bytes()).hexdigest(),'stock':json.loads((base/'stock-run12.json').read_text()),'receiver_processes_found':receiver,'native_log':(r/'logs/cogletd.log').read_text().split('native-phase-v1')[0].strip()}
(base/'diagnostic-run12.json').write_text(json.dumps(receipt,indent=2)+'\n')
print(json.dumps(receipt,indent=2))

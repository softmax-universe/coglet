import subprocess,time,json,os,signal,datetime,re
from pathlib import Path
w=Path(__file__).resolve().parent; out=w/'stability-run89f04e07'; app=w/'reused-host-signed-f3d6876/FaceAcoustic.app'
def volume(): return int(subprocess.check_output(['osascript','-e','output volume of (get volume settings)'],text=True).strip())
def stamp(): return datetime.datetime.now(datetime.timezone.utc).isoformat()
if subprocess.run(['pgrep','-f',str(app/'Contents/MacOS/face-acoustic')],capture_output=True).returncode==0: raise RuntimeError('existing diagnostic; no overlap')
out.mkdir(exist_ok=False); old=volume(); proc=None; armed=False; violation=None; status={}
with (out/'volume-guard.jsonl').open('w',buffering=1) as log:
 def record(**kw): log.write(json.dumps(dict(time=stamp(),**kw))+'\n')
 record(event='preflight',volume=old)
 try:
  quiet=Path.home()/'.hermes/quiet-mode.json'
  if quiet.exists() and json.loads(quiet.read_text()).get('enabled'): raise RuntimeError('quiet mode enabled')
  if not 10<=datetime.datetime.now().hour<19: raise RuntimeError('outside daytime')
  idle=subprocess.check_output(['/usr/sbin/ioreg','-c','IOHIDSystem'],text=True); ns=int(re.search(r'"HIDIdleTime" = (\d+)',idle).group(1)); record(event='hid_idle',seconds=ns/1e9)
  if ns<300e9: raise RuntimeError('HID active')
  env=dict(os.environ,FACE_ACOUSTIC_APP=str(app),FACE_ACOUSTIC_SKIP_BUILD='1')
  args=[str(w/'repo/scripts/acoustic/run.sh'),str(out),'--barge-runs','1','--capture-runs','0','--stimulus-runs','0','--duck-runs','2','--ringdown-runs','1','--seed','1204','--label','bounded-stability-NOT-CONFIRMATION','--output-uid','1E6DE476-0000-0000-0A1D-0104B5502278']
  (out/'design.json').write_text(json.dumps(dict(purpose='one calibration vs later reference discriminator; not proof or gate fitting',expected_rows=11,ringdown=5,barge=4,duck=2,seed=1204,argv=args,stopping='one attempt only; preserve partial; abort volume deviation; 180-second cap'),indent=2)+'\n')
  with (out/'runner.txt').open('w') as f:
   proc=subprocess.Popen(args,env=env,stdout=f,stderr=subprocess.STDOUT,start_new_session=True); start=time.monotonic()
   while proc.poll() is None:
    v=volume()
    if v==90: armed=True
    finished=(out/'log.txt').exists() and (out/'log.txt').read_text().rstrip().endswith('complete')
    record(event='poll',volume=v,armed=armed,complete=finished)
    if armed and v!=90 and not finished: violation=f'output volume changed to {v}'; break
    if not armed and time.monotonic()-start>15: violation='never reached90'; break
    if time.monotonic()-start>180: violation='timeout'; break
    time.sleep(1)
   if violation:
    record(event='VOID',reason=violation); subprocess.run(['pkill','-TERM','-f',str(app/'Contents/MacOS/face-acoustic')]); os.killpg(proc.pid,signal.SIGTERM)
   rc=proc.wait(timeout=30)
  status=dict(status='VOID' if violation else ('COMPLETE' if rc==0 and armed else 'FAILED'),reason=violation,rc=rc,prior_volume=old,not_acceptance=True)
 except Exception as e:
  if proc is not None and proc.poll() is None:
   subprocess.run(['pkill','-TERM','-f',str(app/'Contents/MacOS/face-acoustic')]); os.killpg(proc.pid,signal.SIGTERM)
  status=dict(status='VOID',reason=str(e),prior_volume=old,not_acceptance=True)
 finally:
  subprocess.run(['osascript','-e',f'set volume output volume {old}'],capture_output=True); record(event='restored',volume=volume()); (out/'guard-result.json').write_text(json.dumps(status,indent=2)+'\n')

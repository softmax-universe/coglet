import subprocess,time,json,os,signal,datetime
from pathlib import Path
w=Path(__file__).parent
out=w/'rv-confirm-v2'
out.mkdir(exist_ok=False)
app=w/'route-verified-signed-7183083/FaceAcoustic.app'
def volume(): return int(subprocess.check_output(['/usr/bin/osascript','-e','output volume of (get volume settings)'],text=True).strip())
def stamp():return datetime.datetime.now(datetime.timezone.utc).isoformat()
old=volume(); proc=None; armed=False; violation=None
with (out/'volume-guard.jsonl').open('w',buffering=1) as log:
 def record(**kw):log.write(json.dumps(dict(time=stamp(),**kw))+'\n')
 record(event='preflight',volume=old)
 try:
  quiet=Path.home()/'.hermes/quiet-mode.json'
  if quiet.exists() and json.loads(quiet.read_text()).get('enabled'): raise RuntimeError('quiet mode enabled; no audio')
  idle=subprocess.check_output(['/usr/sbin/ioreg','-c','IOHIDSystem'],text=True)
  import re
  ns=int(re.search(r'"HIDIdleTime" = (\d+)',idle).group(1))
  record(event='hid_idle',seconds=ns/1e9)
  if ns < 300e9:raise RuntimeError('HID active; no audio')
  env=dict(os.environ,FACE_ACOUSTIC_APP=str(app),FACE_ACOUSTIC_SKIP_BUILD='1')
  args=[str(w/'repo/scripts/acoustic/run.sh'),str(out),'--barge-runs','15','--capture-runs','20','--stimulus-runs','20','--duck-runs','20','--ringdown-runs','5','--seed','203','--label','confirm','--output-uid','1E6DE476-0000-0000-0A1D-0104B5502278']
  with (w/'rv-confirm-v2.out').open('w') as f:
   proc=subprocess.Popen(args,env=env,stdout=f,stderr=subprocess.STDOUT,start_new_session=True)
   start=time.monotonic()
   while proc.poll() is None:
    v=volume()
    if v==90:armed=True
    # run.sh restores on exit; complete marker terminates measurement guard.
    finished=(out/'log.txt').exists() and (out/'log.txt').read_text().rstrip().endswith('complete')
    record(event='poll',volume=v,armed=armed,complete=finished)
    if armed and v!=90 and not finished:
     violation=f'output volume changed to {v}';break
    if not armed and time.monotonic()-start>15:violation='volume never reached 90';break
    if time.monotonic()-start>1200:violation='session timeout';break
    time.sleep(1)
   if violation:
    record(event='VOID',reason=violation)
    # Only terminate the exact scratch harness executable.
    subprocess.run(['/usr/bin/pkill','-TERM','-f',str(app/'Contents/MacOS/face-acoustic')])
    os.killpg(proc.pid,signal.SIGTERM)
   rc=proc.wait(timeout=30)
  status=dict(status='VOID' if violation else ('COMPLETE' if rc==0 and armed else 'FAILED'),reason=violation,rc=rc,prior_volume=old)
 except Exception as e:
  status=dict(status='VOID',reason=str(e),prior_volume=old)
 finally:
  subprocess.run(['/usr/bin/osascript','-e',f'set volume output volume {old}'],capture_output=True)
  record(event='restored',volume=volume())
  (out/'guard-result.json').write_text(json.dumps(status,indent=2)+'\n')
  (w/'rv-confirm-v2.rc').write_text(str(status.get('rc',2))+'\n')

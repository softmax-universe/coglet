# One bounded acoustic route-attribution run; NOT a confirmation retry.
from pathlib import Path
import subprocess,json,time,datetime,re,hashlib,os,signal
w=Path(__file__).resolve().parent
base=(w/'route-observer-run89f04e07.py').read_text()
assert hashlib.sha256(base.encode()).hexdigest()=='9c5f1b09baf256e87729f0be8f9750e0c1c6ba5a07c551753e16db7f71a03292'
base=base.replace("out=w/'route-observer-run89f04e07'","out=w/'route-observer-calibration-run89f04e07'")
start=base.index("args=['open'"); end=base.index('\np=subprocess.Popen',start)
base=base[:start]+"args=['open','-n','-W','--stdout',str(out/'stdout.txt'),'--stderr',str(out/'stderr.txt'),str(app),'--args','--calibrate-only','--out',str(out/'diagnostic'),'--timelines',str(w/'repo/spec/fixtures/speech/timelines.json'),'--seed','1205','--label','route-attribution-NOT-CONFIRMATION','--output-uid','1E6DE476-0000-0000-0A1D-0104B5502278']"+base[end:]
base=base.replace("time.sleep(.1)","""v=int(subprocess.check_output(['osascript','-e','output volume of (get volume settings)'],text=True).strip())
 if v!=90:
  subprocess.run(['pkill','-TERM','-f',str(app/'Contents/MacOS/face-acoustic')]); raise RuntimeError('VOID: observed default volume deviation '+str(v))
 time.sleep(.1)""")
# Observe only exact app; no input/output default or service changes.
compile(base,'derived-calibration-route-observer','exec')
quiet=Path.home()/'.hermes/quiet-mode.json'
assert not (quiet.exists() and json.loads(quiet.read_text()).get('enabled')), 'quiet mode enabled'
assert 10<=datetime.datetime.now().hour<19, 'outside daytime'
idle=subprocess.check_output(['/usr/sbin/ioreg','-c','IOHIDSystem'],text=True)
ns=int(re.search(r'"HIDIdleTime" = (\d+)',idle).group(1)); assert ns>300e9, 'HID active'
app=w/'reused-host-signed-f3d6876/FaceAcoustic.app'
assert subprocess.run(['pgrep','-f',str(app/'Contents/MacOS/face-acoustic')],capture_output=True).returncode!=0, 'existing app'
def volume():return int(subprocess.check_output(['osascript','-e','output volume of (get volume settings)'],text=True).strip())
old=volume(); result=dict(purpose='actual route during calibration tones and separate stimulus; not acceptance',seed=1205,hid_idle_seconds=ns/1e9,prior_volume=old)
try:
 subprocess.run(['osascript','-e','set volume output volume 90'],check=True,capture_output=True)
 assert volume()==90
 exec(compile(base,'derived-calibration-route-observer','exec'),{'__file__':__file__})
 result['status']='observer-complete-NOT-ACCEPTANCE'
except Exception as e:
 subprocess.run(['pkill','-TERM','-f',str(app/'Contents/MacOS/face-acoustic')],capture_output=True); result['status']='VOID'; result['reason']=str(e)
finally:
 subprocess.run(['osascript','-e',f'set volume output volume {old}'],capture_output=True); result['restored_volume']=volume(); (w/'route-observer-calibration-run89f04e07/guard-result.json').write_text(json.dumps(result,indent=2)+'\n'); print('GUARD_RESULT',json.dumps(result))

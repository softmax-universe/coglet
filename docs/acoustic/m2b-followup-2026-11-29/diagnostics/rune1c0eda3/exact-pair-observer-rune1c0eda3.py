import ctypes as c,subprocess,json,time,datetime
from pathlib import Path
w=Path(__file__).resolve().parent; out=w/'exact-pair-rune1c0eda3'; out.mkdir(exist_ok=False); app=w/'exact-pair-signed-2cb0ee92/FaceAcoustic.app'
ca=c.CDLL('/System/Library/Frameworks/CoreAudio.framework/CoreAudio')
class A(c.Structure): _fields_=[('selector',c.c_uint32),('scope',c.c_uint32),('element',c.c_uint32)]
def cc(s):return int.from_bytes(s.encode(),'big')
def one(dev,sel,scope='glob',typ=c.c_uint32):
 a=A(cc(sel),cc(scope),0); x=typ(); n=c.c_uint32(c.sizeof(x)); rc=ca.AudioObjectGetPropertyData(dev,c.byref(a),0,None,c.byref(n),c.byref(x)); return [rc,x.value if rc==0 else None]
def array(dev,sel,scope='glob'):
 a=A(cc(sel),cc(scope),0); n=c.c_uint32(); rc=ca.AudioObjectGetPropertyDataSize(dev,c.byref(a),0,None,c.byref(n))
 if rc:return [rc,[]]
 x=(c.c_uint32*(n.value//4))(); rc=ca.AudioObjectGetPropertyData(dev,c.byref(a),0,None,c.byref(n),x); return [rc,list(x) if rc==0 else []]

cf=c.CDLL('/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation')
cf.CFStringGetCString.argtypes=[c.c_void_p,c.c_char_p,c.c_long,c.c_uint32]; cf.CFRelease.argtypes=[c.c_void_p]
def string(dev,sel):
 a=A(cc(sel),cc('glob'),0);v=c.c_void_p();n=c.c_uint32(c.sizeof(v));rc=ca.AudioObjectGetPropertyData(dev,c.byref(a),0,None,c.byref(n),c.byref(v))
 if rc:return [rc,None]
 buf=c.create_string_buffer(4096);ok=cf.CFStringGetCString(v,buf,len(buf),0x08000100);cf.CFRelease(v);return [rc,buf.value.decode() if ok else None]
def inventory():
 return [dict(id=d,uid=string(d,'uid '),name=string(d,'lnam'),input_streams=array(d,'stm#','inpt'),output_streams=array(d,'stm#','outp')) for d in array(1,'dev#')[1]]
before=inventory();defaults_before=dict(input=one(1,'dIn '),output=one(1,'dOut'),system=one(1,'sOut'))
(out/'device-inventory-before.json').write_text(json.dumps(before,indent=2)+'\n')
(out/'defaults-before.json').write_text(json.dumps(defaults_before,indent=2)+'\n')
vol_before=subprocess.check_output(['osascript','-e','output volume of (get volume settings)'],text=True).strip()
uidmap={d['uid'][1]:d['id'] for d in before}
assert uidmap['AppleUSBAudioEngine:Unknown Manufacturer:Unknown USB Audio Device:9EDD88D0:3']==94 and uidmap['1E6DE476-0000-0000-0A1D-0104B5502278']==79
assert subprocess.run(['pgrep','-x','face-acoustic'],capture_output=True).returncode==1

(out/'device-ids.json').write_text(json.dumps({'default_input':one(1,'dIn '),'default_output':one(1,'dOut'),'devices':array(1,'dev#')},indent=2)+'\n')
if subprocess.run(['pgrep','-f',str(app/'Contents/MacOS/face-acoustic')],capture_output=True).returncode==0:raise RuntimeError('audio process already exists')
args=['open','-n','-W','--env','FACE_AUDIO_ROUTE_TRACE=1','--env','FACE_AUDIO_DIAGNOSTIC_EXACT_PAIR=1','--stdout',str(out/'stdout.txt'),'--stderr',str(out/'stderr.txt'),str(app),'--args','--diagnose-reused-host-lifecycle','--cycles','2','--default-input-uid','AppleUSBAudioEngine:Unknown Manufacturer:Unknown USB Audio Device:9EDD88D0:3','--output-uid','1E6DE476-0000-0000-0A1D-0104B5502278','--out',str(out/'diagnostic')]
(out/'launch-command.json').write_text(json.dumps(args,indent=2)+'\n')
p=subprocess.Popen(args,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,start_new_session=True); start=time.monotonic(); rows=[]
while p.poll() is None and time.monotonic()-start<20:
 pids=subprocess.run(['pgrep','-f',str(app/'Contents/MacOS/face-acoustic')],capture_output=True,text=True).stdout.split(); targets=set(map(int,pids))
 for obj in array(1,'prs#')[1]:
  pid=one(obj,'ppid')[1]
  if pid in targets:
   rows.append(dict(time=datetime.datetime.now(datetime.timezone.utc).isoformat(),pid=pid,process_object=obj,input_devices=array(obj,'pdv#','inpt'),output_devices=array(obj,'pdv#','outp'),running_input=one(obj,'piri'),running_output=one(obj,'piro'),default_output=one(1,'dOut'),mac_mini_volume=one(73,'volm','outp',c.c_float),lg_volume=one(79,'volm','outp',c.c_float),mic_volume=one(94,'volm','inpt',c.c_float)))
 time.sleep(.1)
(out/'process-routes.jsonl').write_text(''.join(json.dumps(x,sort_keys=True)+'\n' for x in rows))
print('OPEN_RC',p.wait(timeout=10),'SAMPLES',len(rows)); print('ROUTE_VARIANTS',list({json.dumps({k:v for k,v in x.items() if k not in ['time','pid','process_object']},sort_keys=True) for x in rows}))

after=inventory();defaults_after=dict(input=one(1,'dIn '),output=one(1,'dOut'),system=one(1,'sOut'))
vol_after=subprocess.check_output(['osascript','-e','output volume of (get volume settings)'],text=True).strip()
(out/'device-inventory-after.json').write_text(json.dumps(after,indent=2)+'\n')
(out/'defaults-after.json').write_text(json.dumps(defaults_after,indent=2)+'\n')
(out/'volume-before-after.json').write_text(json.dumps([vol_before,vol_after])+'\n')
print('DEFAULTS_UNCHANGED',defaults_before==defaults_after,'DEVICE_UIDS_UNCHANGED',sorted(x['uid'][1] for x in before)==sorted(x['uid'][1] for x in after),'VOLUME',vol_before,vol_after)
print('STDERR', (out/'stderr.txt').read_text()[-9000:])
print('DIAGNOSTIC_FILES', [str(x) for x in (out/'diagnostic').glob('*')])

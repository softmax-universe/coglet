from pathlib import Path
import sys,json,struct,os
b=Path('/home/ubuntu/t_cc96fd8e87c24fe4');sys.path.insert(0,str(b/'repo/conformance'));from wire import decode
p=Path('/var/lib/cogletd/device/wal/ec8862695d056d42542b50e5df6b152e708dd5d28fc8737bafeb096999004838/state.wal')
times=[];anchors=[];nframes=0
with p.open('rb') as f:
 while True:
  h=f.read(4)
  if not h:break
  n=int.from_bytes(h,'big');raw=f.read(n)
  if len(raw)!=n: print('TRAILING_PARTIAL_FRAME');break
  d=decode(raw);nframes+=1
  st=d.get('state',{});rt=st.get('runtime',{})
  if 'time' in rt:times.append(rt['time'])
  delta=d.get('state_delta_v1',{}).get('runtime',{})
  if isinstance(delta,dict) and 'time' in delta:times.append(delta['time'][0])
print(json.dumps({'hosted_wal_frames':nframes,'hosted_first_runtime_time':times[0] if times else None,'hosted_latest_runtime_time':times[-1] if times else None,'mini_first_request_deadline':15946490,'configured_receiver_clock_offset':0,'hosted_runtime_beyond_mini_deadline':bool(times and times[-1]>=15946490)},indent=2))

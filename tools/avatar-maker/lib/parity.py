"""Same script through lib/player.py and the Swift player; prints the largest difference per channel. Run with Blender's python (numpy)."""
import sys, json, subprocess, struct, numpy as np
import os; R=os.path.dirname(os.path.dirname(os.path.abspath(__file__))); sys.path.insert(0,R+'/lib'); import player
def header(n):
    import glob; d=open(glob.glob(f'{R}/live/Assets/{n:02d}-*.bear')[0],'rb').read(); j=struct.unpack('<I',d[4:8])[0]; return json.loads(d[16:16+j])
TESTS=[(7,'0 base happy;1.2 play hello;2 level 0.7;3 base thinking;4 play sneeze;4.5 play surprised',7),(7,'0 base long-wait',30),(7,'0 base speaking;2 play kiss;3 base sad;3.1 base laughing;3.2 base sleeping',8),(7,'0 base dance;0.5 play tada;1 play facepalm;1.5 play drop;2 level 0.2;4 level 1',8)]
bad=0
for n,script,sec in TESTS:
    pts=header(n)['points']; p=player.Player(pts,n); q=[x.split(' ') for x in script.split(';')]; rows=[]
    for i in range(sec*240):
        while q and float(q[0][0])<=i/240+1e-9:
            _,c,v=q.pop(0); p.set_base(v) if c=='base' else p.play(v) if c=='play' else setattr(p,'level',float(v))
        p.step()
        if i%24==0: rows.append(p.out.copy())
    A=np.array(rows); B=np.array(json.loads(subprocess.run([R+'/live/.build/release/bearshot','dump','--bear',str(n),'--script',script,'--seconds',str(sec)],capture_output=True,text=True).stdout)); e=np.abs(A-B).max(0); k=int(e.argmax()); bad|=e.max()>1e-3; print(n,script[:50],'rows',A.shape,'worst',player.CH[k],'%.2e'%e.max())
print('PARITY','FAIL' if bad else 'OK')

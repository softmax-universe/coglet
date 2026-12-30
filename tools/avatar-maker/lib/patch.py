"""patch.py a.png b.png x,y,name ... : mean sRGB of 9x9 patches in two 480 px frames, side by side, and their ratio in linear light."""
import sys, subprocess
def load(p): return subprocess.run(['ffmpeg','-loglevel','error','-i',p,'-vf','scale=480:480','-f','rawvideo','-pix_fmt','rgb24','-'],capture_output=True).stdout
def lin(c): c/=255; return c/12.92 if c<=.04045 else ((c+.055)/1.055)**2.4
A,B=load(sys.argv[1]),load(sys.argv[2])
for q in sys.argv[3:]:
    x,y,n=q.split(','); x,y=int(x),int(y); v=[]
    for I in (A,B): v.append([sum(lin(I[((y+j)*480+x+i)*3+c]) for i in range(-4,5) for j in range(-4,5))/81 for c in range(3)])
    print(f'{n:9}','blender','%.2f %.2f %.2f'%tuple(v[0]),' live','%.2f %.2f %.2f'%tuple(v[1]),' ratio','%.2f %.2f %.2f'%tuple(a/max(b,1e-4) for a,b in zip(*v)))

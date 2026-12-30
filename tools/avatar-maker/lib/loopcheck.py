"""Pure-maths check of every performance: seam jump versus the largest normal frame step, per channel."""
import sys, os, glob, importlib.util, math
R = os.path.dirname(os.path.dirname(os.path.abspath(__file__))); sys.path[:0] = [R+'/lib', R+'/bears']
import numpy as np, anim, bear
for f in sorted(glob.glob(R+'/bears/b*.py')):
    sp = importlib.util.spec_from_file_location('s', f); m = importlib.util.module_from_spec(sp); sp.loader.exec_module(m); S = bear.resolve(m.SPEC); p = anim.Perf(S); anim.base(p); m.perform(p); M = p.solve()
    bad = []
    for c, v in M.items():
        if c == 't': continue
        d = np.abs(np.diff(v)); s = abs(v[0]-v[-1])
        if s > max(np.percentile(d, 97), 1e-3)*1.5+1e-6: bad.append((c, round(float(s), 4), round(float(d.max()), 4)))
    print(S['name'], 'seam ok' if not bad else bad)

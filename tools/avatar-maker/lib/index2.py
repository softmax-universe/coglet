"""Writes index2.html: bear, colour and behaviour pickers over the rendered clips. python3 lib/index2.py"""
import json, os, glob
R = os.path.dirname(os.path.dirname(os.path.abspath(__file__))); B = json.load(open(R+'/behaviors/behaviors.json')); S = json.load(open(R+'/schemes/schemes.json')); M = json.load(open(R+'/out/manifest.json'))
bears = [dict(n='%02d' % m['number'], name=m['name'], about=m['personality'], loop='out/'+m['video'], poster='out/'+m['poster']) for m in M]
alias = {}; [alias.setdefault(v, []).append(k) for k, v in B['aliases'].items()]
beh = [dict(n=b['name'], g=b['group'], l=b['length'], o=b['loop'], a=b['about'], k=alias.get(b['name'], [])) for b in B['behaviors']]
sch = []
for s in S['schemes']: c = s.get('colors') or {}; sch.append(dict(n=s['name'], label=s['label'], c=[c.get(k) for k in ('main', 'light', 'trim')] if c else None, bg=c.get('bg')))
import struct
pal = {}
for b in bears: d = open(glob.glob(f"{R}/live/Assets/{b['n']}-*.bear")[0], 'rb').read(); pal[b['n']] = json.loads(d[16:16+struct.unpack('<I', d[4:8])[0]])['palette']
blend = {b['n']: sorted(os.path.basename(p)[:-4] for p in glob.glob(f"{R}/out/clips/{b['n']}/*.mp4")) for b in bears}
data = json.dumps(dict(bears=bears, schemes=sch, behaviors=beh, blender=blend, own={k: [p['main'], p['light'], p['trim']] for k, p in pal.items()}, bg={k: p['bg'] for k, p in pal.items()}), separators=(',', ':'), ensure_ascii=False).replace('</', '<\\/')
open(R+'/index2.html', 'w').write(open(R+'/lib/index2.template.html').read().replace('/*DATA*/null', data)); print('index2.html', {k: len(v) for k, v in blend.items()})

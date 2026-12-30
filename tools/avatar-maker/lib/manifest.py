"""Writes out/manifest.json and index.html from the bear files, so text lives in one place."""
import sys, os, glob, json, types, html
R = os.path.dirname(os.path.dirname(os.path.abspath(__file__))); sys.path[:0] = [R+'/lib', R+'/bears']
import importlib.util
L = []
for f in sorted(glob.glob(R+'/bears/b*.py')):
    sp = importlib.util.spec_from_file_location('s', f); m = importlib.util.module_from_spec(sp); sp.loader.exec_module(m); S = m.SPEC; k = f'{S["num"]:02d}-{S["name"].lower()}'
    L.append(dict(number=S['num'], name=S['name'], personality=S['personality'], material=S['material'], thinking=S['thinking'], live=S['live'], video=k+'.mp4', poster=k+'.png', blend=f'../blend/{k}.blend'))
json.dump(L, open(R+'/out/manifest.json', 'w'), indent=2)
e = html.escape
cards = '\n'.join(f'''<li class="bear" id="bear-{b['number']}">
  <div class="stage"><video src="out/{b['video']}" poster="out/{b['poster']}" width="640" height="640" autoplay loop muted playsinline preload="metadata" aria-label="{e(b['name'])}, animated loop"></video><span class="num" aria-hidden="true">{b['number']}</span></div>
  <div class="info"><div class="who"><h2><span class="sr">Number {b['number']}: </span>{e(b['name'])}</h2><p>{e(b['personality'])}</p></div>
  <figure class="mini"><video src="out/{b['video']}" poster="out/{b['poster']}" width="96" height="96" autoplay loop muted playsinline preload="metadata" aria-label="{e(b['name'])} at 96 pixels"></video><figcaption>96 px</figcaption></figure></div>
  <dl><dt>Thinking</dt><dd>{e(b['thinking'])}</dd><dt>Made of</dt><dd>{e(b['material'])}</dd></dl>
</li>''' for b in L)
open(R+'/index.html', 'w').write(f'''<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Ten bears for Babybear</title>
<style>
:root{{--ground:#eef1f6;--ink:#20263a;--soft:#525a73;--card:#fff}}
*{{box-sizing:border-box}}body{{margin:0;background:var(--ground);color:var(--ink);font:16px/1.45 ui-rounded,"SF Pro Rounded",Nunito,system-ui,sans-serif}}
header{{max-width:1360px;margin:0 auto;padding:40px 24px 20px;display:flex;flex-wrap:wrap;gap:12px 32px;align-items:end;justify-content:space-between}}
h1{{margin:0;font-size:clamp(32px,5vw,56px);line-height:1.02;letter-spacing:-.02em;text-wrap:balance}}header p{{margin:0;max-width:46ch;color:var(--soft)}}
#now{{font-variant-numeric:tabular-nums;color:var(--ink);font-weight:700}}
ol{{list-style:none;max-width:1360px;margin:0 auto;padding:8px 24px 64px;display:grid;gap:24px;grid-template-columns:repeat(auto-fill,minmax(min(100%,380px),1fr))}}
.bear{{background:var(--card);border-radius:28px;overflow:hidden;display:flex;flex-direction:column}}
.stage{{position:relative}}.stage video{{display:block;width:100%;height:auto;aspect-ratio:1}}
.num{{position:absolute;left:18px;top:10px;font-size:88px;line-height:1;font-weight:800;color:#fff;letter-spacing:-.05em;text-shadow:0 2px 14px rgb(20 26 50/.38)}}
.info{{display:flex;gap:16px;justify-content:space-between;padding:18px 20px 0}}h2{{margin:0 0 2px;font-size:28px;line-height:1.1}}.who p{{margin:0;color:var(--soft)}}
.mini{{margin:0;flex:none;text-align:center}}.mini video{{display:block;width:96px;height:96px;border-radius:50%}}figcaption{{font-size:12px;color:var(--soft);margin-top:4px}}
dl{{margin:0;padding:12px 20px 22px;display:grid;grid-template-columns:auto 1fr;gap:6px 14px;font-size:15px}}dt{{color:var(--soft)}}dd{{margin:0}}
.sr{{position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)}}
button{{font:inherit;font-weight:700;min-height:44px;padding:0 18px;border:0;border-radius:22px;background:var(--ink);color:#fff;cursor:pointer}}button:focus-visible{{outline:3px solid #4c7df0;outline-offset:3px}}
</style></head><body>
<header><h1>Ten bears for Babybear</h1><div><p>Every loop runs idle, listening, thinking, talking, delight. All ten are on <span id="now">idle</span>.</p></div><button type="button" id="play">Pause all</button></header>
<ol>
{cards}
</ol>
<script>
const v=[...document.querySelectorAll('video')],n=document.getElementById('now'),b=document.getElementById('play');let on=!matchMedia('(prefers-reduced-motion: reduce)').matches;
const beat=t=>t<2?'idle':t<4?'listening':t<7?'thinking':t<9?'talking':'delight';
const set=()=>{{v.forEach(x=>on?x.play().catch(()=>{{}}):x.pause());b.textContent=on?'Pause all':'Play all'}};
b.onclick=()=>{{on=!on;set()}};set();
// keep every loop on the same beat so the bears are easy to compare
setInterval(()=>{{const t=v[0].currentTime;n.textContent=beat(t);if(on)v.forEach(x=>{{const d=Math.abs(x.currentTime-t);if(x.readyState>2&&d>.25&&d<9.75)x.currentTime=t}})}},500);
</script></body></html>''')
print(len(L), 'bears written')

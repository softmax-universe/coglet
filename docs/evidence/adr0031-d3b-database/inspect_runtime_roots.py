import json,re,subprocess
from pathlib import Path
r=Path(__file__).parent/'repo'
def schema(p):
 s=p.read_text();m=re.search(r'pub const SCHEMA_JSON: &str = ("(?:[^"\\]|\\.)*");',s);return json.loads(json.loads(m.group(1)))
old=schema(r/'crates/coglet-types-hub0/src/generated.rs'); new=schema(r/'crates/coglet-types/src/generated.rs')
used=set()
for p in (r/'crates/coglet-runtime/src').rglob('*.rs'):
 used.update(s for s in re.findall(r'"([^"\n]+)"',p.read_text()) if s in old)
def closure(n):
 need=set()
 def visit(n):
  if n in need:return
  need.add(n)
  def walk(x):
   if isinstance(x,dict):
    if x.get('op')=='ref':visit(x['name'])
    for y in x.values():walk(y)
   elif isinstance(x,list):
    for y in x:walk(y)
  walk(old[n])
 visit(n);return need
for n in sorted(used):
 changed=[k for k in closure(n) if old[k]!=new.get(k)]
 if changed:print(n,len(closure(n)),sorted(changed))

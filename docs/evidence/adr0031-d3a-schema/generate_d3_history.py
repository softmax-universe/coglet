import json,re,hashlib
from pathlib import Path
r=Path('repo')
s=(r/'crates/coglet-types-hub0/src/generated.rs').read_text()
m=re.search(r'pub const SCHEMA_JSON: &str = ("(?:[^"\\]|\\.)*");',s)
rules=json.loads(json.loads(m.group(1))); need=set()
def visit(n):
 if n in need:return
 need.add(n)
 def walk(v):
  if isinstance(v,dict):
   if v.get('op')=='ref':visit(v['name'])
   for x in v.values():walk(x)
  elif isinstance(v,list):
   for x in v:walk(x)
 walk(rules[n])
for n in ['hub-signed-ref','hub-build-record']:visit(n)
assert len(need)==14
out=json.dumps({n:rules[n] for n in sorted(need)},indent=2)+'\n'
p=r/'crates/coglet-proto/src/historical_artifact.json'
assert not p.exists()
p.write_text(out)
print('generated exact closure',len(need),'rules',len(out),'bytes',hashlib.sha256(out.encode()).hexdigest())

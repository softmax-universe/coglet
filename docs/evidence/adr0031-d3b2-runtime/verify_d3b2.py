import json,re,subprocess,hashlib
from pathlib import Path
r=Path(__file__).parent/'repo'
s=subprocess.check_output(['git','show','1e972a7c2f4071af346ba5dc45da1ec6cb7f2f01:crates/coglet-types/src/generated.rs'],cwd=r,text=True)
rules=json.loads(json.loads(re.search(r'pub const SCHEMA_JSON: &str = ("(?:[^"\\]|\\.)*");',s).group(1)))
roots=['manifest','step-record','trace','boundary-record','abi::manifest','abi::step-record','abi::trace','abi::boundary-record','database::db-manifest','database::db-step-record','database::db-trace','database::db-boundary-record','hub-build-record','hub-oid','hub-status','debug-read-request','debug-write-request','debug-pause-request','debug-step-request'];need=set()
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
for n in roots:visit(n)
p=r/'crates/coglet-runtime/src/historical_profile.json';kept=json.loads(p.read_text())
assert set(kept)==need
assert all(kept[n]==rules[n] for n in need)
print(json.dumps(dict(source='1e972a7c2f4071af346ba5dc45da1ec6cb7f2f01',roots=roots,closure_count=len(need),missing=[],extra=[],changed=[],sha256=hashlib.sha256(p.read_bytes()).hexdigest()),indent=2))

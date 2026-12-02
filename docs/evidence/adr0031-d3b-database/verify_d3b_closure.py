import json,re,subprocess,hashlib
from pathlib import Path
r=Path(__file__).parent/'repo'
s=subprocess.check_output(['git','show','1e972a7c2f4071af346ba5dc45da1ec6cb7f2f01:crates/coglet-types/src/generated.rs'],cwd=r,text=True)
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
visit('database::db-step-record')
p=r/'crates/coglet-db/src/historical_record.json'; kept=json.loads(p.read_text())
assert set(kept)==need
assert all(kept[n]==rules[n] for n in need)
print(json.dumps(dict(source='1e972a7c2f4071af346ba5dc45da1ec6cb7f2f01',roots=['database::db-step-record'],closure_count=len(need),missing=[],extra=[],changed=[],sha256=hashlib.sha256(p.read_bytes()).hexdigest()),indent=2))

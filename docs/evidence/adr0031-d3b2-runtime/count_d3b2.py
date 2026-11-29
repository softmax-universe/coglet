import re,json,sys
from pathlib import Path
p=Path(sys.argv[1]);s=p.read_text(errors='replace')
marks=list(re.finditer(r'^\s*(?:Running |Doc-tests ).*$',s,re.M));groups=[]
pattern=r'test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out'
keys=['passed','failed','ignored','measured','filtered']
for i,m in enumerate(marks):
 text=s[m.end():marks[i+1].start() if i+1<len(marks) else len(s)]
 summaries=[dict(status=x[0],**dict(zip(keys,map(int,x[1:])))) for x in re.findall(pattern,text)]
 groups.append(dict(target=m[0].strip(),outer=summaries[-1] if summaries else None,children=summaries[:-1]))
outer=[x['outer'] for x in groups if x['outer']];children=[y for x in groups for y in x['children']]
out=dict(log=p.name,outer_summaries=len(outer),outer_totals={k:sum(x[k] for x in outer) for k in keys},nested_summaries=len(children),nested_totals={k:sum(x[k] for x in children) for k in keys},unfinished=[x['target'] for x in groups if x['outer'] is None],targets=groups)
print(json.dumps(out,indent=2))

import json,pathlib,hashlib
p=pathlib.Path(__file__).parent
rows=[json.loads(s) for s in (p/'results.jsonl').read_text().splitlines()]
counts={'count':len(rows),'accepted':sum(r['git'] for r in rows),'rejected':sum(not r['git'] for r in rows),'parse_warning_cases':sum('gitmodulesParse' in r['diagnostics'] for r in rows),'mismatches':sum(r['git'] != r['rust'] for r in rows),'sha256':hashlib.sha256((p/'gitmodules.rs').read_bytes()).hexdigest()}
print(json.dumps(counts,indent=2))
(p/'counts.json').write_text(json.dumps(counts,indent=2))

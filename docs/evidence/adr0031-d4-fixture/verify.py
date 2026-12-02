import ast
import datetime
import hashlib
import json
from pathlib import Path
import subprocess
import xml.etree.ElementTree as ET

here=Path(__file__).parent
root=here.parents[2]
expected='804270d2980ea323f1cb634ba59ae006cd12dec2'
assert subprocess.check_output(['git','rev-parse','HEAD'],cwd=root,text=True).strip()==expected
text=(here/'d4-receiver-full-804270d.log').read_text()
summary=next(ast.literal_eval(line) for line in text.splitlines() if line.startswith("{'cases':"))
assert summary['passed']==len(summary['cases'])==21
assert summary['failed']==summary['skipped']==0 and summary['rejected_evidence_mutants']==147
xml=ET.parse(here/'receiver.xml').getroot()
cases=list(xml.iter('testcase'))
assert len(cases)==21
assert not list(xml.iter('failure')) and not list(xml.iter('error')) and not list(xml.iter('skipped'))
assert not subprocess.check_output(['git','diff','be0c741',expected,'--','conformance','crates/coglet-runtime/examples/support/receiver-fetch-logs-snapshot.json','crates/coglet-runtime/run_receiver_conformance.py'],cwd=root,text=True).strip()
files=[p for p in here.iterdir() if p.is_file() and p.name!='summary.json']
record=dict(observed_at=datetime.datetime.now(datetime.timezone.utc).isoformat(),head=expected,scope='D4 archived fixture execution only, not final PR approval',receiver=summary,xml_count=len(cases),red='new guard 0PASS/1FAIL/3filtered exit101; advertised archived export',inputs='4PASS/0FAIL/0ignored/0filtered exit0',oracle_helpers='6PASS exit0',native_clippy_exit=0,default_clippy_exit=0,forbidden_grep_lines=len((here/'d4-forbidden-grep.txt').read_text().splitlines()),archive_inputs_runner_diff='unchanged against be0c741',sha256={p.name:hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(files)})
(here/'summary.json').write_text(json.dumps(record,indent=2)+'\n')
print(json.dumps({k:v for k,v in record.items() if k!='sha256'},indent=2))

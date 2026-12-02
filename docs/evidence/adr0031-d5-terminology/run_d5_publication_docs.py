import datetime,json,pathlib,re,subprocess,sys
root=pathlib.Path(__file__).parent/'repo'
out=pathlib.Path(__file__).parent/'d5-publication-docs';out.mkdir(exist_ok=True)
source=subprocess.check_output(['git','rev-parse','HEAD'],cwd=root,text=True).strip()
results=[]
for name,cmd in [
 ('transform-bins',['cargo','build','--locked','-j2','-p','coglet-transform','--bins']),
 ('build',['cargo','test','--locked','-j2','-p','coglet-hub','--test','build']),
 ('operator-saga',['cargo','test','--locked','-j2','-p','coglet-hub','--test','operator_saga']),
 ('promotion-admission',['cargo','test','--locked','-j2','-p','coglet-hub','--test','promotion_admission']),
 ('fmt',['cargo','fmt','--all','--check']),('diff',['git','diff','--check'])]:
 started=datetime.datetime.now(datetime.timezone.utc).isoformat()
 with (out/(name+'.log')).open('w') as log:
  p=subprocess.run(cmd,cwd=root,stdout=log,stderr=subprocess.STDOUT,timeout=600)
 text=(out/(name+'.log')).read_text()
 summaries=[list(map(int,m)) for m in re.findall(r'test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out',text)]
 record=dict(name=name,command=cmd,started_at=started,ended_at=datetime.datetime.now(datetime.timezone.utc).isoformat(),exit=p.returncode,summaries=summaries)
 results.append(record);(out/'status.json').write_text(json.dumps(dict(source=source,results=results),indent=2)+'\n');print(json.dumps(record),flush=True)
 if p.returncode:sys.exit(p.returncode)
p=subprocess.run(['git','grep','-n','-i',r'hub\.git\|git_sync\|debug_agent\|back.channel','--','crates'],cwd=root,text=True,stdout=subprocess.PIPE)
assert p.returncode in (0,1)
(out/'forbidden-grep.txt').write_text(p.stdout)
(out/'grep-summary.json').write_text(json.dumps(dict(exit=p.returncode,matches=len(p.stdout.splitlines()),empty=not p.stdout),indent=2)+'\n')
print('ALL DOC/CONSUMER GATES COMPLETE',flush=True)

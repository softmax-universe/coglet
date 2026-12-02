import datetime, json, pathlib, re, subprocess, sys, time
ROOT = pathlib.Path(__file__).parent / 'repo'
OUT = pathlib.Path(__file__).parent / 'd5-terminology'
OUT.mkdir(exist_ok=True)

def run(name, cmd, timeout=600):
    started = datetime.datetime.now(datetime.timezone.utc).isoformat()
    with (OUT / (name + '.log')).open('w') as log:
        result = subprocess.run(cmd, cwd=ROOT, stdout=log, stderr=subprocess.STDOUT, timeout=timeout)
    text = (OUT / (name + '.log')).read_text()
    counts = [tuple(map(int,m)) for m in re.findall(r'test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out',text)]
    record={'name':name,'command':cmd,'started_at':started,'ended_at':datetime.datetime.now(datetime.timezone.utc).isoformat(),'exit':result.returncode,'summaries':counts}
    results.append(record)
    (OUT/'status.json').write_text(json.dumps({'source':source,'results':results},indent=2)+'\n')
    print(json.dumps(record),flush=True)
    if result.returncode: sys.exit(result.returncode)

source=subprocess.check_output(['git','rev-parse','HEAD'],cwd=ROOT,text=True).strip()
results=[]
# Check actual linked files and named Rust tests, not semantic assertions.
sources='\n'.join(p.read_text() for p in (ROOT/'crates/coglet-runtime').rglob('*.rs') if 'target' not in p.parts)
checked=[]
for rel in ['crates/coglet-runtime/router-adapter.md','crates/coglet-runtime/hub-receipt.md']:
    doc=ROOT/rel
    text=doc.read_text()
    for target in re.findall(r'\]\(([^)#]+)(?:#[^)]*)?\)',text):
        assert (doc.parent/target).is_file(), (rel,target)
    table_tests=re.findall(r'`([a-z][a-z0-9_]+)`', '\n'.join(line for line in text.splitlines() if line.startswith('|')))
    names=[name for name in table_tests if name not in ['not_found','permission_denied','invalid_argument','conflict']]
    for name in names:
        assert re.search(r'\bfn\s+'+re.escape(name)+r'\s*\(',sources), (rel,name)
    checked.append({'doc':rel,'named_tests':names})
(OUT/'docs-validation.json').write_text(json.dumps(checked,indent=2)+'\n')
for feature in [[],['--features','native-engine']]:
    label='native' if feature else 'default'
    base=['cargo','test','--locked','-j2','-p','coglet-runtime']+feature
    run(label+'-lib',base+['--lib','--','--test-threads=1'])
    run(label+'-usage',base+['--test','daemon_usage'])
    run(label+'-manage-wire',base+['--test','device_lifecycle','manage_','--','--test-threads=1'])
    run(label+'-clippy',['cargo','clippy','--locked','-j2','-p','coglet-runtime']+feature+['--all-targets','--','-D','warnings'])
run('fmt',['cargo','fmt','--all','--check'])
run('diff',['git','diff','--check'])
result=subprocess.run(['git','grep','-n','-i',r'hub\.git\|git_sync\|debug_agent\|back.channel','--','crates'],cwd=ROOT,text=True,stdout=subprocess.PIPE)
assert result.returncode in (0,1)
(OUT/'forbidden-grep.txt').write_text(result.stdout)
(OUT/'grep-summary.json').write_text(json.dumps({'exit':result.returncode,'matches':len(result.stdout.splitlines()),'empty':not result.stdout},indent=2)+'\n')
print('ALL SCOPED GATES COMPLETE',flush=True)

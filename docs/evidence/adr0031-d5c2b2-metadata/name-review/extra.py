import runpy, pathlib, subprocess, json
P=pathlib.Path(__file__).parent
m=runpy.run_path(str(P/'probe.py'))
results=[]
for size in [100*1024*1024-1,100*1024*1024,100*1024*1024+1]:
    b=b'\0'*size
    f=P/'large-payload';f.write_bytes(b)
    out=subprocess.check_output([str(P/'runner')],input=f'gitatt~1\t{f}\n',text=True)
    rust=bool(int(out.split()[3]));ok,err=m['oracle']('gitatt~1',b)
    results.append({'size':size,'rust':rust,'git_ok':ok,'stderr':err})
    f.unlink()
(P/'large-results.json').write_text(json.dumps(results,indent=2))
print(json.dumps(results,indent=2));assert all(r['rust']==r['git_ok'] for r in results)

import pathlib,subprocess,time,json
B=pathlib.Path(__file__).parent
out=[]
for n in [100000,200000,400000]:
 data=b'[submodule "'+b'x'*n+b'"]\n'+b'x\n'*n
 for danger in [False,True]:
  v=data+(b'update=!bad\n' if danger else b'')
  start=time.monotonic();r=subprocess.run([str(B/'harness')],input='gitmod~1 100644 '+v.hex()+'\n',text=True,capture_output=True,check=True)
  assert r.stdout.strip()==('0' if danger else '1')
  out.append(dict(header_len=n,keys=n,danger=danger,bytes=len(v),seconds=time.monotonic()-start,accepted=r.stdout.strip()=='1'))
(B/'complexity.json').write_text(json.dumps(out,indent=2));print(json.dumps(out,indent=2))
s=json.loads((B/'summary.json').read_text());t=json.loads((B/'strict_summary.json').read_text());print('combined differential cases:',s['unique_cases']+t['cases'])

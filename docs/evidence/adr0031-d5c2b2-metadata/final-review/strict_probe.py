import pathlib,subprocess,hashlib,zlib,json,os,collections,time
B=pathlib.Path(__file__).parent;R=B/'strict_oracle'
E={k:v for k,v in os.environ.items() if not k.startswith('GIT_')};E.update(GIT_CONFIG_NOSYSTEM='1',GIT_CONFIG_GLOBAL='/dev/null',LC_ALL='C',HOME=str(B/'home'),XDG_CONFIG_HOME=str(B/'xdg'))
def git(*a):return subprocess.run(['/usr/bin/git','--no-replace-objects','--git-dir='+str(R),'-c','core.attributesFile=/dev/null','-c','core.hooksPath=/dev/null','-c','protocol.allow=never',*a],env=E,capture_output=True)
assert git('init','--bare').returncode==0
cases=[]
def make(name,data,position='tip',target_kind='blob',dual=False):
 objects={}
 def obj(k,b):
  oid=hashlib.sha1(k.encode()+b' '+str(len(b)).encode()+b'\0'+b).hexdigest();objects[oid]=(k,b);return oid
 def commit(t,parent=None):return obj('commit',b'tree '+t.encode()+(b'\nparent '+parent.encode() if parent else b'')+b'\nauthor A <a@a> 1 +0000\ncommitter A <a@a> 1 +0000\n\nx\n')
 ordinary=obj('tree',b'')
 target=obj(target_kind,b'' if target_kind=='tree' else data)
 mode='40000' if target_kind=='tree' else '100644'
 root=obj('tree',mode.encode()+b' '+name.encode()+b'\0'+bytes.fromhex(target))
 if dual:
  # Same blob also has an ordinary name and a second protected kind.
  root=obj('tree',b'100644 aaa\0'+bytes.fromhex(target)+b'100644 '+name.encode()+b'\0'+bytes.fromhex(target)+b'100644 ~1234567\0'+bytes.fromhex(target))
 if position=='tip':tip=commit(root)
 elif position=='ancestor':tip=commit(ordinary,commit(root))
 else:tip=commit(ordinary);commit(root)
 return objects,tip
for position in ['tip','ancestor','unreachable']:
 for name in ['gitmod~1','gitatt~1','~1234567','.gi\u200ctmodules','.g\u200ditattributes','gitmod~5','gitatt~1\u200c']:
  for data in [b'',b'[bad\n[submodule "x"]\nupdate=!bad',b'[submodule "x"]\nupdate=!bad\n[bad',b'[submodule ".."]\nx',b'x'*2047,b'x'*2048,b'\0'+b'x'*2048]:
   cases.append((position+':'+name,make(name,data,position)))
  cases.append(('directory:'+name+':'+position,make(name,b'',position,'tree')))
 for name in ['gitmod~1','gitatt~1']:
  for data in [b'# ok',b'[submodule "x"]\nupdate=!bad',b'x'*2048]:cases.append(('shared-dual:'+position,make(name,data,position,dual=True)))
# Missing and wrongly typed references exercise exact strict wiring, not just metadata functions.
for name in ['gitmod~1','gitatt~1','ordinary~file']:
 for target in ['blob','tree','commit','missing']:
  objects,tip=make(name,b'# okay')
  tree_id=next(i for i,(k,b) in objects.items() if k=='tree' and b)
  k,b=objects[tree_id];old=b[-20:].hex()
  if target=='missing':objects.pop(old)
  elif target!='blob':objects[old]=(target,objects[old][1]) # fsck detects object-hash corruption as well as bad type
  cases.append(('reference:'+name+':'+target,(objects,tip)))
p=subprocess.Popen([str(B/'strict_harness')],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
counts=collections.Counter();mismatches=[]
with (B/'strict_results.jsonl').open('w') as f:
 for group,(objects,tip) in cases:
  paths=[]
  for oid,(k,b) in objects.items():
   path=R/'objects'/oid[:2]/oid[2:];path.parent.mkdir(exist_ok=True);path.write_bytes(zlib.compress(k.encode()+b' '+str(len(b)).encode()+b'\0'+b));paths.append(path)
  p.stdin.write('|'.join(k+':'+oid+':'+b.hex() for oid,(k,b) in objects.items())+'\n');p.stdin.flush();actual=p.stdout.readline().strip()=='1'
  result=git('fsck','--full','--strict','--no-reflogs','--no-dangling',tip);expected=result.returncode==0
  rec=dict(group=group,tip=tip,rust=actual,git=expected,diagnostics=result.stderr.decode('utf8','backslashreplace'))
  f.write(json.dumps(rec)+'\n');counts[str(expected)]+=1
  if actual!=expected:mismatches.append(rec);print('MISMATCH',rec)
  for path in paths:path.unlink()
p.stdin.close();assert p.wait()==0
s=dict(head='67df2487f036f15371464ee20be69e660fca4e69',cases=len(cases),outcomes=dict(counts),mismatches=len(mismatches));(B/'strict_summary.json').write_text(json.dumps(s,indent=2));print(json.dumps(s,indent=2))

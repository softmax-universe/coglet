import pathlib, subprocess, hashlib, zlib, json, os, random, time, collections
B=pathlib.Path(__file__).parent
E={k:v for k,v in os.environ.items() if not k.startswith('GIT_')}
E.update(GIT_CONFIG_NOSYSTEM='1',GIT_CONFIG_GLOBAL='/dev/null',GIT_TERMINAL_PROMPT='0',HOME=str(B/'home'),XDG_CONFIG_HOME=str(B/'xdg'),LC_ALL='C')
R=B/'oracle'
def git(*a): return subprocess.run(['/usr/bin/git','--no-replace-objects','--git-dir='+str(R),'-c','core.attributesFile=/dev/null','-c','core.hooksPath=/dev/null','-c','protocol.allow=never',*a],env=E,capture_output=True)
assert git('init','--bare').returncode==0
created=[]
def obj(kind, data):
 raw=kind+b' '+str(len(data)).encode()+b'\0'+data
 oid=hashlib.sha1(raw).hexdigest(); p=R/'objects'/oid[:2]/oid[2:];p.parent.mkdir(exist_ok=True);p.write_bytes(zlib.compress(raw));created.append(p);return bytes.fromhex(oid)
def oracle(name,mode,data):
 target=obj(b'tree' if mode=='40000' else b'blob', b'' if mode=='40000' else data)
 root=obj(b'tree',mode.encode()+b' '+name.encode()+b'\0'+target)
 tip=obj(b'commit',b'tree '+root.hex().encode()+b'\nauthor A <a@a> 1 +0000\ncommitter A <a@a> 1 +0000\n\nm\n')
 r=git('fsck','--full','--strict','--no-reflogs','--no-dangling',tip.hex())
 for p in set(created):p.unlink()
 created.clear()
 return r.returncode==0,r.stderr.decode('utf8','backslashreplace')
C={}
def add(group,data,name='gitmod~1',mode='100644'): C.setdefault((name,mode,data),group)
H=b'[submodule "x"]\n'; D=b'update=!exec\n'
# Callback timing, raw section NULs and signed-byte EOF at every position.
for name in [b'..',b'./..',b'x/../z',b'x\\..\\z',b'..x',b'x..',b'',b'x',b'x.url',b'x.update']:
 for tail in [b'',b'\0',b'\0ignored',b'.url\0x',b'.path\0x',b'.update\0x',b'.unknown\0x']:
  for key in [b'unknown',b'url',b'path',b'update']:
   for val in [b'!exec',b'-option',b'http://h/%0a',b'ok']:
    add('raw-scopes',b'[submodule "'+name+tail+b'"]\n'+key+b'='+val+b'\n')
for seed in [H+D,H+b'url=../%0a\n',H+b'path=-option\n',b'[submodule ".."]\nx\n',H+b'x=ok\n'+D]:
 for pos in range(len(seed)+1):
  for token in [b'\xff',b'\x80',b'\0',b'\r',b'\v',b'\f',b'\r\n',b'\\\n',b'"',b'#',b';']:
   add('insertion',seed[:pos]+token+seed[pos:])
# Decode only after first colon, segmented user/password/host/path.
parts=[b'%0a',b'%00%0a',b'%0a:x',b':%0a',b'x%0a:y',b'x:y%0a',b'%250a',b'%00',b'%0A',b'\\n',b'']
for scheme in [b'http://',b'http::http://',b'http::ftp://',b'ftp://',b'ftps://',b'https://',b'git://',b'./',b'../',b'./../']:
 for a in parts:
  for b in parts:
   for template in [a+b'@h/'+b,a+b':'+b+b'@h/x',b'h/'+a+b':'+b,b'h'+a+b'?'+b]:
    add('url-components',H+b'url="'+scheme+template+b'"\n')
# Independent random grammar corruption.
r=random.Random(612438)
seeds=[H+D,H+b'url=http::https://h/x%0a\n',H+b'path=-bad\n',b'[submodule "x.update\0ignored"]\nrandom=!bad\n',b'[submodule ".."]\nunknown\n',H+b'x=1\n'+D]
alphabet=bytes(range(256))
for i in range(3000):
 s=bytearray(r.choice(seeds))
 for j in range(r.randrange(1,5)):
  pos=r.randrange(len(s)+1)
  if r.randrange(3)==0: del s[pos:pos+r.randrange(1,5)]
  else:s[pos:pos]=bytes(r.choices(alphabet,k=r.randrange(1,4)))
 add('random',bytes(s))
# Name recognition and dual scope, directory rejection, harmless near misses.
for name in ['gitmod~1','gitatt~4','~1234567','gi~12345','gi7~1234','gi7eba~1','gi7d29~1','gitmod~5','gi7eba~0','~0234567','.gi\u200ctmodules','.gitat\ufefftributes','.g\u200dit','a~123456','.gitmod~1']:
 for data in [b'',H+D,b'x'*2047,b'x'*2048,b'x'*2048+b'\0',b'x\0'+b'y'*2200]:
  for mode in ['100644','100755','40000']:add('names-and-modes',data,name,mode)
for n in [2046,2047,2048,2049,4096]:
 for prefix in [b'',b'x\n',b'\0']:
  for suffix in [b'',b'\n',b'\r\n',b'\0'+b'y'*2200]:add('attributes',prefix+b'x'*n+suffix,'gitatt~1')
p=subprocess.Popen([str(B/'harness')],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
counts=collections.Counter(); mismatches=[]; outcomes=collections.Counter();start=time.monotonic()
with (B/'results.jsonl').open('w') as f:
 for i,((name,mode,data),group) in enumerate(C.items()):
  p.stdin.write(name+' '+mode+' '+data.hex()+'\n');p.stdin.flush()
  actual=p.stdout.readline().strip()=='1';expected,diag=oracle(name,mode,data)
  rec=dict(i=i,group=group,name=name,mode=mode,hex=data.hex(),rust=actual,git=expected,diagnostics=diag)
  f.write(json.dumps(rec)+'\n');counts[group]+=1;outcomes[str(expected)]+=1
  if actual!=expected:mismatches.append(rec);print('MISMATCH',json.dumps(rec),flush=True)
  if i and i%2000==0:print('progress',i,flush=True)
p.stdin.close();assert p.wait()==0
summary=dict(head='67df2487f036f15371464ee20be69e660fca4e69',git_version=git('--version').stdout.decode().strip(),unique_cases=len(C),groups=dict(counts),outcomes=dict(outcomes),mismatches=len(mismatches),seconds=time.monotonic()-start)
(B/'summary.json').write_text(json.dumps(summary,indent=2));(B/'mismatches.json').write_text(json.dumps(mismatches,indent=2));print(json.dumps(summary,indent=2))

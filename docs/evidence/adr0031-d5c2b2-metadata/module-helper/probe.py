import pathlib, subprocess, os, hashlib, zlib, json, random, time
BASE=pathlib.Path(__file__).parent
REPO=BASE/'oracle'
ENV={k:v for k,v in os.environ.items() if not k.startswith('GIT_')}
ENV.update(GIT_CONFIG_NOSYSTEM='1',GIT_CONFIG_GLOBAL='/dev/null',GIT_TERMINAL_PROMPT='0',LC_ALL='C',HOME=str(BASE/'home'),XDG_CONFIG_HOME=str(BASE/'xdg'))
def git(*args): return subprocess.run(['/usr/bin/git','--git-dir='+str(REPO),*args],env=ENV,capture_output=True)
assert git('init','--bare').returncode==0
OBJ=REPO/'objects'
def obj(kind,data):
 raw=kind+b' '+str(len(data)).encode()+b'\0'+data
 oid=hashlib.sha1(raw).hexdigest(); p=OBJ/oid[:2]/oid[2:]; p.parent.mkdir(exist_ok=True);p.write_bytes(zlib.compress(raw)); return oid,p
def oracle(data):
 blob,p=obj(b'blob',data)
 tree,q=obj(b'tree',b'100644 gitmod~1\0'+bytes.fromhex(blob))
 commit,r=obj(b'commit',b'tree '+tree.encode()+b'\nauthor A <a@a> 1 +0000\ncommitter A <a@a> 1 +0000\n\nx\n')
 result=git('fsck','--full','--strict','--no-reflogs','--no-dangling',commit)
 p.unlink();q.unlink();r.unlink()
 return result.returncode==0,result.stderr.decode('utf8','backslashreplace')
CASES=[]
def add(tag,data): CASES.append((tag,data))
H=b'[submodule "x"]\n'
D=b'update=!evil\n'
# Concrete report regressions, including warnings before/after security callbacks.
for x in [b'',b'garbage',b'[bad',b'[bad\n'+H+D,H+D+b'[bad',b'\xef\xbb\xbf'+H+D,b'\xff'+H+D,H+b'x=\xff\n'+D,H+b'x=\x80\n'+D,H+b'update="\\x21evil"\n'+D,H+b'update=!evil\nupdate=checkout',H+b'update=checkout\nupdate=!evil',H+b'update=!\\\nevil',H+b'update=" !evil"',b'[submodule ".."]',b'[submodule ".."]\nurl ; comment',b'[submodule ".."]\nurl',b'[submodule.x]UPDATE=!evil',b'[submodule]update=!evil',b'[include]\npath=/missing\n',b'[submodule "x"]update=!evil']:
 add('report',x)
# Header and C-string behavior; harmless unknown keys still check names.
headers=[b'[submodule "'+n+b'"]' for n in [b'',b'x',b'..',b'../x',b'x/../y',b'x\\..',b'/../',b'...',b'..x',b'x.y',b'x\x00',b'x.url\x00ignored',b'..\x00x',b'X',b'\x80',b'\xfe',b'x\\"y',b'x\\\\y',b'x\\ny',b'x\r',b'x\xff']]
headers += [b'[submodule.x]',b'[SUBMODULE.X]',b'[submodule..]',b'[submodule.]',b'[submodule]',b'[submodule.x.url]',b'[submodule "x" ]',b'[submodule\t"x"]',b'[submodule\r"x"]',b'[submodule\n"x"]',b'[submodule "x"]',b'[]',b'[submodule "x\x00url"]']
keys=[b'x',b'url',b'path',b'update',b'URL',b'Update',b'up-date',b'url\x00',b'url ;comment',b'url#comment',b'url\\',b'url.',b'1key']
vals=[b'',b'=!evil',b'=-bad',b'=../%0aevil',b'=https:///x',b'=ok',b'="\\q"',b'=a\x00!evil',b'=\xff',b'=\x80',b'="!evil"']
for h in headers:
 for k in keys:
  for v in vals:
   add('header-key-value',h+b'\n'+k+v+b'\n'+H+D)
# Distinct URL decode and credential delimiter behavior.
urls=[b'',b'-x',b'../%0aevil',b'../%00%0aevil',b'../..//evil',b'..\\..\\/evil',b'..\\..\\\\evil',b'./../:x',b'./:x',b'../%0a:x',b'git://foo%0abar/x',b'https:///x',b'HTTPS:///x',b'http::https:///x',b'http::x',b'http:::://x',b'http://%00',b'http://%0a',b'http://x/%0a:q',b'http://x/:q%0a',b'http://x/%00%0a',b'http://u%0a:x@host',b'http://u:x%0a@host',b'http://u%0a:x:y@host',b'http://u:x%0a:y@host',b'http://u@host?%0a',b'http://x/#%0a',b'http://x/:a%0a',b'http://x/a%0a:z']
for scheme in [b'http',b'https',b'ftp',b'ftps',b'HTTP',b'git',b'file']:
 for rest in [b'://host/path',b'://',b':///x',b'://?x',b'://#x',b'://user@host',b'://u:p@host',b'://u:p@',b'://u@@h',b'://[::1]/',b'::http://h/%0a',b'::://x',b'::foo://x',b'://h%0a:x',b'://h:x%0a',b'://u%0a:p@h',b'://u:p%0a@h',b'://h/a%0a:b',b'://h/a:b%0a']:
  urls.append(scheme+rest)
for u in urls: add('url',H+b'url="'+u+b'"\n')
# Every possible byte in significant syntactic contexts.
for b in range(256):
 c=bytes([b])
 for prefix,suffix in [(H+b'x=',b'\n'+D),(H+b'update=',b'!evil\n'),(H+b'url=http://h/',b'%0a\n'),(b'[submodule "x',b'"]\n'+D),(H+b'up',b'date=!evil\n'),(H+b'x="',b'"\n'+D),(b'',H+D),(H+b'x=\\',b'\n'+D),(H+b'x=\r',b'\n'+D)]:
  add('all-bytes',prefix+c+suffix)
# Reproducible grammar mutation, retaining valid danger targets often enough.
rng=random.Random(243)
seeds=[H+D,H+b'url=http://u:p@host/a%0a:b\n',H+b'path=-bad',b'[submodule ".."]\nx=yes',H+b'x=ok\n'+D,b'[submodule.x]\nupdate=!evil',H+b'url=../..//evil',H+b'url=git://foo%0abar/x']
alphabet=b'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 []\t\r\n"\\=;#./:%!@?_-\x00\x80\xef\xfe\xff'
for i in range(6500):
 data=bytearray(rng.choice(seeds))
 for _ in range(rng.randrange(1,6)):
  pos=rng.randrange(len(data)+1); op=rng.randrange(3)
  if op==0 and pos<len(data): del data[pos:min(pos+rng.randrange(1,5),len(data))]
  elif op==1 and pos<len(data): data[pos]=rng.choice(alphabet)
  else: data[pos:pos]=bytes(rng.choices(alphabet,k=rng.randrange(1,5)))
 add('mutation',bytes(data))
# Deduplicate inputs, not just tags.
unique={}
for tag,data in CASES: unique.setdefault(data,tag)
p=subprocess.Popen([str(BASE/'harness')],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
start=time.monotonic(); counts={}; mismatches=[]; log=BASE/'results.jsonl'
with log.open('w') as f:
 for i,(data,tag) in enumerate(unique.items()):
  p.stdin.write(data.hex()+'\n');p.stdin.flush();actual=p.stdout.readline().strip()=='1'
  expected,diag=oracle(data)
  counts[tag]=counts.get(tag,0)+1
  record={'i':i,'tag':tag,'hex':data.hex(),'rust':actual,'git':expected,'diagnostics':diag}
  f.write(json.dumps(record)+'\n')
  if actual!=expected:
   mismatches.append(record)
   if len(mismatches)<=30: print('MISMATCH',json.dumps(record),flush=True)
  if i and i%1000==0: print('progress',i,flush=True)
p.stdin.close();assert p.wait()==0
summary={'git_version':git('--version').stdout.decode().strip(),'unique_cases':len(unique),'groups':counts,'mismatches':len(mismatches),'seconds':time.monotonic()-start,'results':str(log)}
(BASE/'summary.json').write_text(json.dumps(summary,indent=2));(BASE/'mismatches.json').write_text(json.dumps(mismatches,indent=2))
print(json.dumps(summary,indent=2))

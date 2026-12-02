import subprocess, pathlib, hashlib, zlib, json, os, shutil
P=pathlib.Path(__file__).parent
repo='/home/ubuntu/.hermes/kanban/workspaces/t_01a2104f04bd501f/repo'
sha='55581a60ebfecbe42b9664bbc728b9d07e88abef'
source=subprocess.check_output(['git','show',sha+':crates/coglet-proto/src/validator/metadata.rs'],cwd=repo)
(P/'metadata.rs').write_bytes(source)
(P/'runner.rs').write_text('''use std::io::{self, BufRead};
type Result<T> = std::result::Result<T, ()>;
fn invalid(_: &str) {}
#[path="metadata.rs"] mod metadata;
fn main() { for line in io::stdin().lock().lines() { let line=line.unwrap(); let mut x=line.split('\\t'); let name=x.next().unwrap(); let path=x.next().unwrap(); let k=metadata::classify(name); let b=std::fs::read(path).unwrap(); println!("{} {} {} {}", k.git as u8,k.modules as u8,k.attributes as u8,metadata::attributes(&b).is_ok() as u8); } }
''')
subprocess.run(['rustc','+1.100.0','--edition=2024',str(P/'runner.rs'),'-o',str(P/'runner')],check=True,cwd=P)
g=P/'oracle'; g.mkdir(exist_ok=True)
env={'PATH':'/usr/bin:/bin','LC_ALL':'C','GIT_CONFIG_NOSYSTEM':'1','GIT_CONFIG_GLOBAL':'/dev/null','GIT_ATTR_NOSYSTEM':'1','GIT_NO_REPLACE_OBJECTS':'1'}
subprocess.run(['git','init','--bare',str(g)],check=True,env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
def obj(kind,b):
    raw=kind.encode()+b' '+str(len(b)).encode()+b'\0'+b
    h=hashlib.sha1(raw).hexdigest(); p=g/'objects'/h[:2]/h[2:];p.parent.mkdir(exist_ok=True);p.write_bytes(zlib.compress(raw));return h,p
previous=[]
def oracle(name,payload,directory=False):
    global previous
    for p in previous:p.unlink(missing_ok=True)
    previous=[]
    h,p=obj('tree' if directory else 'blob',b'' if directory else payload);previous.append(p)
    h,p=obj('tree',('40000 ' if directory else '100644 ').encode()+name.encode()+b'\0'+bytes.fromhex(h));previous.append(p)
    h,p=obj('commit',f'tree {h}\nauthor Test <test@example.invalid> 1 +0000\ncommitter Test <test@example.invalid> 1 +0000\n\nmsg\n'.encode());previous.append(p)
    out=subprocess.run(['git','-c','core.attributesFile=/dev/null','-c','core.hooksPath=/dev/null','-c','protocol.allow=never','fsck','--full','--strict','--no-reflogs','--no-dangling',h],cwd=g,env=env,capture_output=True)
    return out.returncode==0,out.stderr.decode(errors='replace')
# Names exercise every fallback prefix length, digit limits, ordinary aliases,
# HFS insertion at every position, and HFS+NTFS non-composition.
names=set(['ordinary~file','git~1','git~2','git~1x','.git','.GIT','.gitmodules','.gitattributes'])
for ordinary,fallback in [('gitmod','gi7eba'),('gitatt','gi7d29')]:
    for digit in '0123456789': names.add(ordinary+'~'+digit);names.add(ordinary.upper()+'~'+digit)
    for i in range(7):
        for digits in ['1'+'2'*(6-i),'9'*(7-i),'0'+'2'*(6-i),'1'+'a'*(6-i)]:
            for prefix in [fallback[:i],fallback[:i].upper(),'x'*i]:names.add(prefix+'~'+digits)
        for length in [max(0,6-i),8-i]:names.add(fallback[:i]+'~'+'1'*length)
ignored=list(range(0x200c,0x2010))+list(range(0x202a,0x202f))+list(range(0x206a,0x2070))+[0xfeff]
for cp in ignored+[0x200b,0x2060,0x180e,0x034f]:
    c=chr(cp)
    for needle in ['.git','.gitmodules','.gitattributes','gitmod~1','gitatt~1','~1234567']:
        for i in range(len(needle)+1): names.add(needle[:i]+c+needle[i:])
# fsck diagnostics disclose the kinds separately, including dual-kind aliases.
benign=P/'benign';benign.write_bytes(b'# harmless\n')
ordered=sorted(names)
run=subprocess.run([str(P/'runner')],input=''.join(n+'\t'+str(benign)+'\n' for n in ordered),text=True,capture_output=True,check=True)
classifications={n:tuple(map(int,r.split())) for n,r in zip(ordered,run.stdout.splitlines())}
records=[];mismatches=[]
for name in ordered:
    kg,km,ka,_=classifications[name]
    # Invalid module syntax and overlong attributes expose independent classification.
    for payload,tag in [(b'[broken\n','modules'),(b'x'*2048,'attributes')]:
        ok,err=oracle(name,payload)
        oracle_git='hasDotgit' in err
        oracle_modules='gitmodulesParse' in err
        oracle_attrs='gitattributesLineLength' in err
        if (kg or name.lower()=='git~1',km if tag=='modules' else ka)!=(bool(oracle_git),int(oracle_modules if tag=='modules' else oracle_attrs)):
            mismatches.append({'name':name,'tag':tag,'rust':[kg,km,ka],'ok':ok,'stderr':err})
        records.append({'name':name,'tag':tag,'ok':ok,'stderr':err})
# Bounds independently use exact Rust function against fsck.
bounds=[b'',b'x'*2047,b'x'*2048,b'x'*2046+b'\r\n',b'x'*2047+b'\r\n',b'x'*2047+b'\n'+b'x'*2047,b'\0'+b'x'*2048,b'x'*2047+b'\0'+b'x'*2048,b'x'*2048+b'\0',b'x'*2047+b'\r',b'x'*2047+b'\n',b'x\0'+b'x'*4096]
for i,b in enumerate(bounds):
    f=P/f'payload-{i}';f.write_bytes(b)
    r=subprocess.check_output([str(P/'runner')],input=f'gitatt~1\t{f}\n',text=True);rust=bool(int(r.split()[3]))
    ok,err=oracle('gitatt~1',b)
    records.append({'bound':i,'size':len(b),'rust':rust,'ok':ok,'stderr':err})
    if rust!=ok:mismatches.append(records[-1])
# Directory behavior.
for name in ordered:
    kg,km,ka,_=classifications[name]
    ok,err=oracle(name,b'',True)
    expected=not (kg or km or ka)
    if name.lower() in ['.git','.gitmodules','.gitattributes','git~1']:expected=False
    records.append({'directory':name,'expected':expected,'ok':ok,'stderr':err})
    if expected!=ok:mismatches.append(records[-1])
(P/'results.json').write_text(json.dumps({'sha':sha,'names':len(ordered),'cases':len(records),'mismatches':mismatches,'records':records},indent=2))
print(json.dumps({'sha':sha,'names':len(ordered),'cases':len(records),'mismatch_count':len(mismatches),'mismatches':mismatches[:30]},indent=2))

import pathlib,subprocess,shlex,json
P=pathlib.Path
src=P('/home/ubuntu/t_cc96fd8e87c24fe4/run12')
assert not (src/'runtime.wal').exists()
assert (src/'surface/ledger.cbor').read_bytes()==b'\xa0'
remote=r'''import pathlib,tarfile,sys,json,os
base=pathlib.Path('/Users/daveey/Library/Caches/hermes-coglet-fixtures')
root=base/'cc96-r12'
assert not root.exists()
root.mkdir(mode=0o700)
with tarfile.open(fileobj=sys.stdin.buffer,mode='r|') as t:
 for m in t:
  p=pathlib.PurePosixPath(m.name)
  assert not p.is_absolute() and '..' not in p.parts and not m.issym() and not m.islnk()
  t.extract(m,root)
old='/home/ubuntu/t_cc96fd8e87c24fe4/run12'
for name in ['runtime.json','work_router.json']:
 p=root/name;s=p.read_text();assert old in s;p.write_text(s.replace(old,str(root)));p.chmod(0o600)
assert not (root/'runtime.wal').exists()
assert (root/'surface/ledger.cbor').read_bytes()==b'\xa0'
print('PRISTINE_TRANSFER_OK')
'''
p=subprocess.Popen(['tar','-C',str(src),'-cf','-','.'],stdout=subprocess.PIPE)
r=subprocess.run(['python3','/home/ubuntu/t_cc96fd8e87c24fe4/mini-ip.py','python3 -c '+shlex.quote(remote)],stdin=p.stdout)
p.stdout.close(); assert p.wait()==0 and r.returncode==0

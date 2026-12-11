import pathlib,subprocess,shlex,json
P=pathlib.Path
src=P('/home/ubuntu/t_cc96fd8e87c24fe4/run9b')
assert not (src/'runtime.wal').exists()
assert (src/'surface/ledger.cbor').read_bytes()==b'\xa0'
remote=r'''import pathlib,tarfile,sys,json,os
base=pathlib.Path('/Users/daveey/Library/Caches/hermes-coglet-fixtures')
root=base/'cc96-r9'
assert not root.exists()
root.mkdir(mode=0o700)
with tarfile.open(fileobj=sys.stdin.buffer,mode='r|') as t:
 for m in t:
  p=pathlib.PurePosixPath(m.name)
  assert not p.is_absolute() and '..' not in p.parts and not m.issym() and not m.islnk()
  t.extract(m,root)
old='/home/ubuntu/t_cc96fd8e87c24fe4/run9b'
for name in ['runtime.json','work_router.json']:
 p=root/name;s=p.read_text();assert old in s;p.write_text(s.replace(old,str(root)));p.chmod(0o600)
assert not (root/'runtime.wal').exists()
assert (root/'surface/ledger.cbor').read_bytes()==b'\xa0'
print('PRISTINE_TRANSFER_OK')
'''
p=subprocess.Popen(['tar','-C',str(src),'-cf','-','.'],stdout=subprocess.PIPE)
r=subprocess.run(['python3','/home/ubuntu/t_cc96fd8e87c24fe4/mini-ip.py','python3 -c '+shlex.quote(remote)],stdin=p.stdout)
p.stdout.close(); assert p.wait()==0 and r.returncode==0
# Existing reviewed lifecycle helper preserves executor generation and all old links.
s=(src.parent/'pin_fresh.py').read_text()
for old,new in [('/run8c','/run9'),('hub:e9b893fc9af1a9d923015eeff49b8485093f833dcceddea824ab76a10135569b','hub:34e6f02fdf6746d9708eadb8b01367708dc50f0a1e23a9e77bf2171f0b9cb9ad'),('coglet:8b8a3b06c9c38194b51c41fca6e481577fe91a15776aa690647ff30732536d70','coglet:a27226fb9f6d62a398c77eb3e0d7d659a9ee054b7a9c46ebec22a7e737e231d4'),('0e6ced5ebac54e5f929eeaefb4bb9851','0440d6220b1344ad9dcf41856da89774')]:
 assert old in s;s=s.replace(old,new)
out=src.parent/'pin_run9.py';assert not out.exists();out.write_text(s)
subprocess.run(['sudo','-n','flock','/opt/coglet/bin/.work-wait-deploy.lock','python3',str(out)],check=True)

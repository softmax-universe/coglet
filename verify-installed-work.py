#!/usr/bin/python3
"""Read-only installed Work rollout verification; emits no payloads or secrets."""
import hashlib
import json
import os
from pathlib import Path
import secrets
import socket
import sqlite3
import subprocess
import urllib.request

RELEASE = Path('/opt/coglet/releases/t_0a8157e13076440d-d046e2b9')
BACKUP = Path('/var/lib/cogletd/deployments/t_0a8157e13076440d-attempt2')
r = json.loads(Path('/etc/cogletd/router.json').read_text())
h = json.loads(Path('/etc/cogletd/hub.json').read_text())
br = json.loads((BACKUP/'router.json').read_text())
bh = json.loads((BACKUP/'hub.json').read_text())
e = json.loads((BACKUP/'deployment.json').read_text())
manifest = json.loads((BACKUP/'release.json').read_text())

def run(*args):
    return subprocess.check_output(args, text=True, timeout=15).strip()

def digest(path, length=None):
    out = hashlib.sha256()
    with Path(path).open('rb') as f:
        if length is None:
            return hashlib.file_digest(f, 'sha256').hexdigest()
        while length:
            chunk = f.read(min(1024*1024, length))
            assert chunk, 'WAL prefix truncated'
            out.update(chunk)
            length -= len(chunk)
    return out.hexdigest()

out = {'commit':e['commit'], 'release':str(RELEASE), 'units':{}}
for unit, binary in [('cogletd','work-installed-host'),('coglet-hub','coglet-hub')]:
    assert run('systemctl','is-active',unit)=='active'
    pid = run('systemctl','show',unit,'-p','MainPID','--value')
    assert Path('/proc/'+pid+'/exe').resolve()==RELEASE/binary
    assert run('systemctl','show',unit,'-p','NRestarts','--value')=='0'
    out['units'][unit]={'pid':int(pid),'binary':binary,'active':True,'restarts':0}
assert all(digest(RELEASE/name)==value for name,value in manifest['binary_sha256'].items())
out['release_binary_hashes_verified'] = manifest['binary_sha256']
assert {k:v for k,v in r.items() if k not in ('validator_path','work_executor')}=={k:v for k,v in br.items() if k!='validator_path'}
assert h=={k:v for k,v in bh.items() if k not in ('peering','work_adapter')}
assert r['validator_path']==str(RELEASE/'coglet-runtime-git-validator')
assert r['work_executor']['peering']['links']==bh['peering']['links']
assert len(r['work_executor']['peering']['links'])==2
out['unrelated_configuration_preserved']=True
out['two_peer_pins_preserved']=True
out['work_executor_configured']=True
out['work_endpoint']=r['work_executor']['listen']
assert 'work_adapter' not in h and 'peering' not in h
out['sole_work_transport_owner']=True
for path, value in e['before_wals'].items():
    assert Path(path).stat().st_size >= value['bytes']
    assert digest(path,value['bytes'])==value['sha256']
out['original_wal_prefixes_unchanged']=True
out['wal_files_checked']=len(e['before_wals'])
db=sqlite3.connect('file:/var/lib/cogletd/hub/kernel.db?mode=ro', uri=True)
for table, prior in e['prior_rows'].items():
    rows=sorted(db.execute('SELECT * FROM '+table).fetchall(),key=repr)
    assert len(rows)==prior['count']
    assert hashlib.sha256(repr(rows).encode()).hexdigest()==prior['sha256']
out['original_work_custody_unchanged']=True
out['custody_table_counts']={k:v['count'] for k,v in e['prior_rows'].items()}
policy=db.execute('SELECT policy FROM work_ask_policy WHERE target=?',[r['work_executor']['target']]).fetchone()
assert policy and json.loads(policy[0])==r['work_executor']['ask']
out['same_store_ask_policy_pinned']=True
out['work_ask_bindings']=db.execute('SELECT count(*) FROM work_ask_binding').fetchone()[0]
db.close()
# Challenge-echo readiness is a local observation only; no new Work ID or dispatch.
challenge=secrets.token_hex(32)
ready=r['readiness']['socket']
query = json.dumps({'version':2,'method':'gateway_origin_ready','target':r['work_executor']['target'],'challenge':challenge,'expect_instance':None})+'\n'
probe = '''import socket,sys
with socket.socket(socket.AF_UNIX) as s:
 s.settimeout(5)
 s.connect(sys.argv[1])
 s.sendall(sys.argv[2].encode())
 reply=b''
 while not reply.endswith(b'\\n'):
  chunk=s.recv(8192)
  assert chunk
  reply+=chunk
  assert len(reply)<=32768
 print(reply.decode(),end='')
'''
v=json.loads(subprocess.check_output(['/usr/bin/python3','-c',probe,ready,query],user=r['readiness']['uid'],group=r['readiness']['uid'],extra_groups=[],text=True,timeout=10))
assert v['ok'] and v['challenge']==challenge
assert v['target']==r['work_executor']['target'] and v['lifecycle']=='running'
out['runtime_readiness']={'ok':v['ok'],'lifecycle':v['lifecycle'],'target':v['target']}
token=Path('/home/ubuntu/.hermes/pool-llm/serve.token').read_text().strip()
req=urllib.request.Request('http://127.0.0.1:8765/health',headers={'Authorization':'Bearer '+token})
with urllib.request.urlopen(req,timeout=10) as response:
    assert response.status==200 and json.load(response)['ok']
out['subscription_pool_health']=True
pid=out['units']['cogletd']['pid']
assert any(entry.startswith(b'COGLET_WORK_POOL_TOKEN=') for entry in Path('/proc/'+str(pid)+'/environ').read_bytes().split(b'\0'))
out['transient_pool_credential_injected']=True
print(json.dumps(out,indent=2))

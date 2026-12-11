from pathlib import Path
import json,subprocess,os,sys
b=Path('/home/ubuntu/t_cc96fd8e87c24fe4');repo=b/'repo';r=b/'run12'
assert not r.exists(), 'one authorized fresh fixture only'
old=json.loads((b/'run9b/work_router.json').read_text()); w=json.loads(bytes.fromhex(json.loads((b/'run9b/runtime.json').read_text())['setup']['initial_files']['/code/face/work.json']))
hub=old['peering']['links'][0]['remote_router'][4:]
env=os.environ.copy();env['COGLET_QUALIFY_APPLE_GUEST']=str(repo/'target/debug/examples/qualify_apple_guest')
cmd=['python3',str(repo/'apps/softmax-mac/tools/install_steel_thread.py'),'--output-dir',str(r),'--wal',str(r/'runtime.wal'),'--hosted-hub',hub,'--hosted-address','100.104.201.88:56873','--hosted-executor',w['executor'],'--coglet-hub','/opt/coglet/releases/main-863143fa/coglet-hub']
print('INSTALL_COMMAND',cmd,flush=True)
subprocess.run(cmd,cwd=repo,env=env,check=True)
assert not (r/'runtime.wal').exists();assert (r/'surface/ledger.cbor').read_bytes()==b'\xa0'
config=json.loads((r/'runtime.json').read_text());link=json.loads((r/'work_router.json').read_text())['peering']['links'][0]
receipt={'face':config['setup']['manifest']['id'],'local_router':link['local_router'],'household':link['household'],'pristine':True}
(b/'install12-receipt.json').write_text(json.dumps(receipt,indent=2)+'\n');print(json.dumps(receipt))

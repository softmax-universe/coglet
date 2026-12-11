import json,pathlib,sqlite3,subprocess,os,copy,time
P=pathlib.Path
snap=P('/var/lib/cogletd/t_cc96fd8e87c24fe4/run12');snap.mkdir(mode=0o700)
paths=[P('/etc/cogletd/hub.json'),P('/etc/cogletd/router.json')]
before=[p.read_bytes() for p in paths]
for p,b in zip(paths,before):(snap/(p.name+'.before')).write_bytes(b)
conn=lambda:sqlite3.connect('file:/var/lib/cogletd/hub/kernel.db?mode=ro',uri=True)
def links():
 with conn() as c:return c.execute('select link,origin,active,body from work_router_links order by link').fetchall()
old=links()
local='hub:9fdc36bee8ca6259f40602418fff63d23891c27d2c6ce6c25286074ebbdaa2d8'
face='coglet:aba3e1faee834efe227eaab163235fd44b770ed74ae0b00d45b0f8a49cec81b8'
pin=json.loads(P('/var/lib/cogletd/t_cc96fd8e87c24fe4/pin.json').read_bytes());pin.update(household='daf4790bef00441cb20632b87700df62',remote_router=local,origin=face,owner=face,recv_actor=local[4:])
peer={k:pin[k] for k in ['household','local_router','remote_router','attending']}
new=[json.loads(b) for b in before]
for i,d in enumerate(new):
 holder=d if i==0 else d['work_executor'];ls=holder['peering']['links'];assert peer not in ls;ls.append(peer)
 probe=copy.deepcopy(d);(probe if i==0 else probe['work_executor'])['peering']['links'].pop();assert probe==json.loads(before[i])
q=snap/'pin.json';q.write_text(json.dumps(pin));q.chmod(0o600);os.chown(q,988,983);os.chown(snap,988,983)
run=lambda *a:subprocess.run(a,check=True)
def replace(p,b):
 st=p.stat();q=p.with_name(p.name+'.run8');q.write_bytes(b);os.chmod(q,st.st_mode&0o777);os.chown(q,st.st_uid,st.st_gid);os.replace(q,p)
# Reuse the existing hosted executor authorization, never mint a new generation
# that could supersede the original MacBook. The public lifecycle API installs
# only this new immutable route; pin-work then installs its bilateral routes.
source=[json.loads(r[3]) for r in old if r[1]=='coglet:05006446c94a342e45eb47d175bb8121e2fe28133a147035a71e6d446fc041d7'];assert len(source)==1
seed=source[0]
for k in ['household','remote_router','origin','owner','recv_actor']:seed[k]=pin[k]
seedfile=snap/'new-link.json';seedfile.write_text(json.dumps(seed));seedfile.chmod(0o600);os.chown(seedfile,988,983)
helper='/var/lib/cogletd/t_cc96fd8e87c24fe4/pin_run12_link'
run('install','-m','0755','-o','cogletd','-g','cogletd','/home/ubuntu/t_cc96fd8e87c24fe4/repo/target/release/examples/pin_run12_link',helper)
run('systemctl','stop','coglet-hub','cogletd')
try:
 run('sudo','-n','-u','cogletd',helper,'/var/lib/cogletd/hub/kernel.db',str(seedfile))
 run('sudo','-n','-u','cogletd','/opt/coglet/releases/main-863143fa/coglet-hub','pin-work','/var/lib/cogletd/hub',str(q))
 for p,d in zip(paths,new):replace(p,(json.dumps(d,indent=2)+'\n').encode())
except BaseException:
 for p,b in zip(paths,before):replace(p,b)
 run('sudo','-n','-u','cogletd',helper,'/var/lib/cogletd/hub/kernel.db',str(seedfile),'--revoke')
 raise
finally:
 run('systemctl','start','cogletd','coglet-hub')
time.sleep(4);run('systemctl','is-active','cogletd','coglet-hub')
after=links();assert [r for r in after if r[1]!=face]==old;assert len([r for r in after if r[1]==face and r[2]==1])==1
for p,d in zip(paths,new):assert json.loads(p.read_bytes())==d
receipt={'schema':'mini-fresh-additive-pin/v1','existing_links_unchanged':True,'face':face,'new_link_count':len(after),'previous_link_count':len(old),'configs_only_append_one_peer':True,'auth_composition_unmodified':True}
(snap/'receipt.json').write_text(json.dumps(receipt,indent=2)+'\n');print(json.dumps(receipt))

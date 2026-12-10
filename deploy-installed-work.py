#!/usr/bin/python3
"""One installed Work rollout. No guest dispatch or clock/custody rewriting."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import time

CARD = 't_0a8157e13076440d'
SHA = 'd046e2b9dd6dc9acd82c20c373e51f9420a530e0'
RELEASE = Path('/opt/coglet/releases/' + CARD + '-d046e2b9')
BACKUP = Path('/var/lib/cogletd/deployments/' + CARD + '-attempt2')
DROP = '99-installed-work-host.conf'
BINARIES = ('coglet', 'coglet-hub', 'cogletd', 'work-installed-host', 'coglet-transform', 'coglet-runtime-git-validator')
ROUTER = Path('/etc/cogletd/router.json')
HUB = Path('/etc/cogletd/hub.json')


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True, timeout=120).stdout


def digest(path):
    with Path(path).open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def atomic(path, data, mode=0o600, uid=0, gid=0):
    path = Path(path)
    tmp = path.with_name(path.name + '.installed-work-tmp')
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, mode)
    try:
        with os.fdopen(fd, 'wb') as f:
            f.write(data if isinstance(data, bytes) else data.encode())
            f.flush()
            os.fsync(f.fileno())
        os.chown(tmp, uid, gid)
        os.chmod(tmp, mode)
        os.replace(tmp, path)
        dfd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(dfd)
        finally:
            os.close(dfd)
    finally:
        tmp.unlink(missing_ok=True)


def rows(db):
    result = {}
    for table in ('work_router_links','work_router_items','work_router_msgs','work_router_retirements','peering_links'):
        present = db.execute('SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type="table" AND name=?)', [table]).fetchone()[0]
        if not present:
            continue
        data = sorted(db.execute('SELECT * FROM '+table).fetchall(), key=repr)
        result[table] = {'count':len(data), 'sha256':hashlib.sha256(repr(data).encode()).hexdigest()}
    return result


assert os.geteuid() == 0
# Invoke ONLY via sudo flock /opt/coglet/bin/.work-wait-deploy.lock.
# The caller keeps that lock through this process and its children.
assert '--lock-held' in sys.argv
# All canonical configuration reads below occur while holding that lock.
assert all((RELEASE / n).is_file() for n in (*BINARIES, 'work-host-launch.py'))
assert not BACKUP.exists(), 'Refuse duplicate rollout; inspect existing evidence first'
run('/opt/coglet/bin/cogletd-preflight.sh')
r = json.loads(ROUTER.read_text())
h = json.loads(HUB.read_text())
assert 'work_executor' not in r
assert len(h['peering']['links']) == 2
assert len(r['targets']) >= 1
assert r.get('profile') is None
assert all(not Path('/etc/systemd/system/'+n+'.service.d/'+DROP).exists() for n in ('cogletd','coglet-hub'))
# Existing subscription pool token: systemd copies it into transient credentials;
# do not vend a cloud key, persist another token or alter pool authorization.
pool_token = Path('/home/ubuntu/.hermes/pool-llm/serve.token')
assert pool_token.is_file() and not pool_token.is_symlink()
assert pool_token.stat().st_uid == 1000 and not pool_token.stat().st_mode & 0o077
import socket
with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
    sock.bind(('0.0.0.0',56873))

BACKUP.mkdir(parents=True, mode=0o700)
os.chmod(BACKUP,0o700)
for p in (ROUTER,HUB):
    shutil.copy2(p, BACKUP / p.name)
    (BACKUP / (p.name+'.owner.json')).write_text(json.dumps({'uid':p.stat().st_uid,'gid':p.stat().st_gid,'mode':p.stat().st_mode & 0o777}))
(BACKUP/'units-before.txt').write_text(run('systemctl','cat','cogletd','coglet-hub','cogletd-work'))
(BACKUP/'release.json').write_text(json.dumps({'commit':SHA,'binary_sha256':{n:digest(RELEASE/n) for n in BINARIES},'started_at':time.time()},indent=2))
# Stop only the canonical units that own the affected receiver and transport.
# Their existing WAL flock / SQLite guards remain authoritative; no other
# service is excluded and no original attempted Work ID is retried.
run('systemctl','stop','coglet-hub','cogletd')
try:
    for unit in ('cogletd','coglet-hub'):
        assert run('systemctl','show',unit,'-p','MainPID','--value').strip()=='0'
    wal_root = Path(r['wal_root'])
    before_wals = {}
    for p in wal_root.glob('*/state.wal'):
        target = BACKUP/'wal'/p.parent.name/p.name
        target.parent.mkdir(parents=True,mode=0o700)
        shutil.copy2(p,target)
        before_wals[str(p)]={'bytes':p.stat().st_size,'sha256':digest(p)}
        assert digest(target)==before_wals[str(p)]['sha256']
    # Use SQLite backup APIs; never restore or overwrite canonical custody DBs.
    for source,name in (('/var/lib/cogletd/hub/kernel.db','kernel.db'),(r['authority_path'],'authority.sqlite')):
        src = sqlite3.connect('file:'+source+'?mode=ro',uri=True)
        dst = sqlite3.connect(BACKUP/name)
        src.backup(dst)
        dst.close()
        src.close()
    db=sqlite3.connect('file:/var/lib/cogletd/hub/kernel.db?mode=ro',uri=True)
    prior_rows=rows(db)
    link_rows=db.execute("SELECT body FROM work_router_links WHERE role='executor' AND active=1").fetchall()
    assert len(link_rows)==1
    link=json.loads(link_rows[0][0])
    target=link['executor']
    assert target in r['targets'] and h['work_adapter']['coglet']==target
    assert all(not a['addresses'] for a in h['peering']['drive']['peers'].values()), 'Do not discard outbound routing'
    assert any(p['remote_router']==link['remote_router'] for p in h['peering']['links'])
    db.close()
    gateway=h['gateway']
    policy={k:gateway[k] for k in ('route','provider','endpoint','model','max_output_tokens','max_prompt_bytes','input_micro_per_token','output_micro_per_token','budget')}
    policy.update(sender=gateway['actor'],secret_name='COGLET_WORK_POOL_TOKEN',timeout_ms=30000)
    r['validator_path']=str(RELEASE/'coglet-runtime-git-validator')
    r['work_executor']={'root':'/var/lib/cogletd/hub','identity_path':'/var/lib/cogletd/hub/hub.key','listen':'0.0.0.0:56873','target':target,'source':h['work_adapter']['surface'],'peering':{'links':h['peering']['links']},'ask':policy}
    # Move BOTH unchanged transport pins to the sole native Work receiver. The
    # old sampled drive epoch/adapter are not copied, renewed or guessed.
    del h['peering']
    del h['work_adapter']
    for path,value in ((ROUTER,r),(HUB,h)):
        m=json.loads((BACKUP/(path.name+'.owner.json')).read_text())
        atomic(path,json.dumps(value,indent=2)+'\n',m['mode'],m['uid'],m['gid'])
    runtime_drop='''[Service]
ExecStart=
ExecStart={release}/work-host-launch.py
LoadCredential=pool-token:/home/ubuntu/.hermes/pool-llm/serve.token
Restart=on-failure
'''.format(release=RELEASE)
    hub_drop='''[Service]
ExecStartPre=
ExecStartPre=/opt/coglet/bin/cogletd-preflight.sh
ExecStartPre=/bin/rm -f /var/lib/cogletd/hub/bootstrap.json /var/lib/cogletd/hub/operator.sock
ExecStart=
ExecStart=/bin/sh -c 'exec {release}/coglet-hub serve /var/lib/cogletd/hub /etc/cogletd/hub.json > /var/lib/cogletd/hub/bootstrap.json'
'''.format(release=RELEASE)
    atomic('/etc/systemd/system/cogletd.service.d/'+DROP,runtime_drop,0o644)
    atomic('/etc/systemd/system/coglet-hub.service.d/'+DROP,hub_drop,0o644)
    evidence={'commit':SHA,'release':str(RELEASE),'before_wals':before_wals,'prior_rows':prior_rows,'two_pins_preserved':r['work_executor']['peering']['links']==json.loads((BACKUP/'hub.json').read_text())['peering']['links'],'legacy_adapter_removed':True,'fresh_drive_epoch_created':False,'native_clock_reset':False,'store':'/var/lib/cogletd/hub/kernel.db','work_listen':'0.0.0.0:56873','pool_credential':'existing local pool token via systemd transient credential, no persisted copy','configured_at':time.time()}
    atomic(BACKUP/'deployment.json',json.dumps(evidence,indent=2)+'\n')
    run('systemctl','daemon-reload')
    run('systemctl','start','coglet-hub')
    # Bounded startup verification, not a soak. Hold lock through health check.
    for _ in range(100):
        pid = run('systemctl','show','cogletd','-p','MainPID','--value').strip()
        if pid != '0' and Path('/proc/'+pid+'/exe').resolve() == RELEASE/'work-installed-host':
            logs=run('journalctl','-u','cogletd','_PID='+pid,'--no-pager','-o','cat')
            if '"installed_work":"listening"' in logs:
                break
        time.sleep(0.1)
    else:
        raise RuntimeError('Installed Work startup health failed')
    assert run('systemctl','is-active','coglet-hub').strip()=='active'
    evidence['startup_healthy']=True
    evidence['runtime_pid']=int(pid)
    atomic(BACKUP/'deployment.json',json.dumps(evidence,indent=2)+'\n')
    print(json.dumps({'configured':True,'release':str(RELEASE),'backup':str(BACKUP),'two_pins_preserved':evidence['two_pins_preserved']}))
except BaseException:
    # Restore config/unit selection only. Never roll back native WAL or SQLite.
    subprocess.run(['systemctl','stop','coglet-hub','cogletd'],capture_output=True,timeout=120)
    for path in (ROUTER,HUB):
        m=json.loads((BACKUP/(path.name+'.owner.json')).read_text())
        atomic(path,(BACKUP/path.name).read_bytes(),m['mode'],m['uid'],m['gid'])
    for unit in ('cogletd','coglet-hub'):
        Path('/etc/systemd/system/'+unit+'.service.d/'+DROP).unlink(missing_ok=True)
    run('systemctl','daemon-reload')
    run('systemctl','start','coglet-hub')
    print('Rollout failed; canonical configs and unit selection restored; custody DBs/WAL not restored',file=sys.stderr)
    raise

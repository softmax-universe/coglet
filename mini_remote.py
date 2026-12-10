import os, re, subprocess, sys, tempfile
ip = '100.87.145.127'
env = dict(os.environ)
a = subprocess.check_output(['ssh-agent', '-s'], text=True)
for name in ('SSH_AUTH_SOCK', 'SSH_AGENT_PID'):
    env[name] = re.search(name + r'=([^;]+);', a).group(1)
try:
    subprocess.run(['ssh-add', '-'], input=env.pop('MAC_MINI_SSH_KEY').strip()+'\n', text=True, env=env, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    parts=env['MAC_MINI_SSH_HOST_KEY'].strip().split()
    if not parts[0].startswith(('ssh-', 'ecdsa-')): parts=parts[1:]
    with tempfile.TemporaryDirectory(dir=os.environ['TMPDIR']) as d:
        kh=d+'/known_hosts'
        with open(kh,'w') as f: f.write(ip+' '+' '.join(parts)+'\n')
        rc=subprocess.run(['ssh','-o','StrictHostKeyChecking=yes','-o','BatchMode=yes','-o','ConnectTimeout=15','-o','UserKnownHostsFile='+kh,env['MAC_MINI_SSH_USER'].strip()+'@'+ip,sys.argv[1]],env=env).returncode
finally:
    subprocess.run(['ssh-agent','-k'],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
sys.exit(rc)

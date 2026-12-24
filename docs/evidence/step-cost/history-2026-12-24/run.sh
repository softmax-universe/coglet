# Usage: bash zz/run.sh STEPS VARIANT[:receipts]...
set -uo pipefail
STEPS=$1; shift
W=$PWD
mkdir -p /tmp/bin zz/out
printf '#!/bin/sh\nexec uname -n\n' >/tmp/bin/hostname; chmod +x /tmp/bin/hostname
export PATH=/tmp/bin:$PATH
git clone -q https://github.com/softmax-universe/coglet.git /tmp/src
git -C /tmp/src checkout -q 2c290abe5d0f227f6cfc409041864f44da2f4840
echo "nodename $(uname -n)"; uname -srm; python3 -c "import os;print('cpus',os.cpu_count());print([l for l in open('/proc/cpuinfo') if 'model name' in l][0].strip())"
for spec in "$@"; do
  v=${spec%%:*}; mode=${spec#$v}; mode=${mode#:}
  name=$v${mode:+-$mode}${TAG:-}; n=1; while [ -e zz/out/$name.jsonl ]; do n=$((n+1)); name=$v${mode:+-$mode}${TAG:-}-$n; done
  cp zz/bin/$v /tmp/probe; chmod +x /tmp/probe
  echo "== $name loadavg $(cat /proc/loadavg)"
  rc=0; timeout 200 /tmp/probe $W/zz/out/$name.jsonl $STEPS $mode 2>zz/out/$name.stderr || rc=$?
  echo "exit $rc loadavg $(cat /proc/loadavg)"; grep -v '^T ' zz/out/$name.stderr
  python3 - zz/out/$name.jsonl zz/out/$name.stderr <<'E'
import json,sys,collections
r=[json.loads(l) for l in open(sys.argv[1])]
for a in range(0,len(r),100):
    c=r[a:a+100]
    print(a, {k[:-3]:round(sorted(x[k] for x in c)[len(c)//2]/1e6,1) for k in c[0] if k.endswith('_ns')}, c[-1]['wal_bytes']//10**6, 'MB')
t=collections.defaultdict(list)
for l in open(sys.argv[2]):
    if l.startswith('T '):
        _,k,n=l.split(); t[k].append(int(n)/1e6)
for k,v in sorted(t.items()):
    n=len(v); m=lambda s: round(sorted(s)[len(s)//2],2) if s else None
    print(k,'calls',n,'median first tenth',m(v[:n//10]),'last tenth',m(v[-(n//10):]),'total s',round(sum(v)/1000,1))
E
done

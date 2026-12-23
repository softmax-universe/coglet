#!/usr/bin/env bash
# Usage: run.sh NAME STEPS, from the directory holding bin/step_history_probe.
# The probe reads source_commit at run time from the path it was built in
# (/tmp/src), so that checkout is recreated here.
set -euo pipefail
NAME=$1 STEPS=$2 W=$PWD
COMMIT=e0052bd12ec2ba7104a23b7b6a069ebb72000fa6
mkdir -p /tmp/bin out
printf '#!/bin/sh\nexec uname -n\n' >/tmp/bin/hostname; chmod +x /tmp/bin/hostname
export PATH=/tmp/bin:$PATH
if [ ! -d /tmp/src ]; then
  git clone -q https://github.com/softmax-universe/coglet.git /tmp/src
  git -C /tmp/src fetch -q origin $COMMIT
  git -C /tmp/src checkout -q $COMMIT
fi
snapshot() {
  echo "== $1 $(date -u +%FT%TZ)"
  echo "loadavg $(cat /proc/loadavg)"
}
{
  echo "nodename $(uname -n)"; uname -srm
  grep -m1 'model name' /proc/cpuinfo; echo "cpus $(nproc)"; grep MemTotal /proc/meminfo
  df -T /tmp | tail -1
  sha256sum bin/step_history_probe
  snapshot before
} >out/$NAME.host.txt
cp bin/step_history_probe /tmp/probe && chmod +x /tmp/probe
rc=0
timeout 270 /tmp/probe "$W/out/$NAME.jsonl" "$STEPS" 2>out/$NAME.stderr || rc=$?
{ snapshot after; echo "exit $rc"; } >>out/$NAME.host.txt
cat out/$NAME.host.txt out/$NAME.stderr
python3 - out/$NAME.jsonl <<'E'
import json,sys
r=[json.loads(l) for l in open(sys.argv[1])]
print(len(r))
for a in range(0,len(r),100):
    c=r[a:a+100]
    print(a, {k[:-3]:round(sorted(x[k] for x in c)[len(c)//2]/1e6,1) for k in c[0] if k.endswith('_ns')}, c[-1]['wal_bytes']//10**6, 'MB')
E

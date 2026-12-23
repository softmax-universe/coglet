#!/usr/bin/env bash
set -uo pipefail
OUT="$PWD/zz-out2"; mkdir -p "$OUT"
BIN="$PWD/step_cost_probe"; chmod +x "$BIN"
COMMIT=6828418830fcc43157a4990fb729359a7386b176
git clone -q https://github.com/softmax-universe/coglet.git /tmp/coglet
git -C /tmp/coglet checkout -q $COMMIT
# The image has no hostname(1); the probe records host from it. Report the kernel nodename unchanged.
mkdir -p /tmp/shim; printf '#!/bin/sh\nexec uname -n\n' > /tmp/shim/hostname; chmod +x /tmp/shim/hostname
export PATH=/tmp/shim:$PATH
busy() { python3 -c 'import time
def r(): return [int(x) for x in open("/proc/stat").readline().split()[1:9]]
a=r(); time.sleep(5); d=[y-x for x,y in zip(a,r())]; print(f"{100*(sum(d)-d[3]-d[4])/sum(d):.1f}")'; }
state() { echo "$1 utc=$(date -u +%FT%TZ) loadavg=\"$(cat /proc/loadavg)\" host_cpu_busy_pct_5s=$(busy)"; }
{
  echo "nodename=$(uname -n)"; echo "kernel=$(uname -srvm)"
  echo "boot_id=$(cat /proc/sys/kernel/random/boot_id)"
  grep -m1 'model name' /proc/cpuinfo; echo "online_cpus=$(nproc)"; grep MemTotal /proc/meminfo
  echo "cgroup_cpu_max=$(cat /sys/fs/cgroup/cpu.max 2>/dev/null)"
  echo "virt_hypervisor_flag=$(grep -m1 -c ' hypervisor' /proc/cpuinfo)"
  python3 -c 'for l in open("/proc/mounts"):
    f=l.split()
    if f[1] in ("/","/tmp"): print("mount:", f[1], f[2], f[3].split(",lowerdir")[0])'
  echo "TMPDIR=${TMPDIR:-unset}"
  state start
} > "$OUT/host.txt"
for w in $(seq 1 18); do
  python3 -c 'import os,sys; sys.exit(os.getloadavg()[0]>=4)' && break; sleep 10
done
echo "quiet_wait_iterations=$w (10s each, threshold load1<4, max 18)" >> "$OUT/host.txt"
for n in 1 2 3; do
  state "run$n-before" >> "$OUT/host.txt"
  "$BIN" --out "$OUT/run$n.jsonl" --warmup 20 --steps 100 --rate-hz 10 2> "$OUT/run$n.stderr"
  rc=$?
  echo "run$n-exit=$rc" >> "$OUT/host.txt"
  state "run$n-after" >> "$OUT/host.txt"
  [ $rc -eq 0 ] || break
  (cd /tmp/coglet && python3 -B -m tools.offline cost step "$OUT/run$n.jsonl" --json --expected-steps 100) > "$OUT/run$n.report.json"
  echo "run$n-report-exit=$?" >> "$OUT/host.txt"
done
cat "$OUT"/host.txt "$OUT"/*.stderr "$OUT"/*.report.json
(cd "$OUT" && sha256sum run*.jsonl run*.report.json)

# Usage: bash zz/build.sh before|after|inst
set -uo pipefail
V=$1
W=$PWD
BASE=2c290abe5d0f227f6cfc409041864f44da2f4840
python3 - <<'E'
s=open('docs/evidence/step-cost/history-2026-12-23/build.sh').read()
s=s[s.index('set -euo pipefail'):s.index('rustc -vV')].replace('set -euo pipefail','set -uo pipefail')
open('/tmp/tc.sh','w').write(s)
E
SECONDS=0
. /tmp/tc.sh
echo "toolchain at $SECONDS s"; command -v cargo cmake
git clone -q https://github.com/softmax-universe/coglet.git /tmp/src
git -C /tmp/src checkout -q $BASE
P=crates/coglet-runtime/examples/step_history_probe.rs
cp $W/$P /tmp/src/$P
mkdir -p $W/zz/bin
cd /tmp/src
if [ $V = after ]; then for f in journal.rs journal/commit.rs execution/dispatch.rs execution/mod.rs execution/service_delivery.rs; do cp $W/crates/coglet-runtime/src/$f crates/coglet-runtime/src/$f; done; fi
if [ $V = inst ]; then python3 $W/zz/instrument.py || exit 1; fi
left=$((285-SECONDS))
timeout $left cargo build --release --locked -p coglet-runtime --features native-engine --example step_history_probe >/tmp/build.log 2>&1 || { echo "failed/timeout at $SECONDS s"; tail -30 /tmp/build.log; exit 1; }
cp /tmp/target/release/examples/step_history_probe $W/zz/bin/$V
sha256sum $W/zz/bin/$V
echo "built at $SECONDS s"

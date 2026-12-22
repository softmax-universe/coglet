# usage: bash .tmp-run.sh [cargo feature args]
. ./.tmp-env.sh
[ -f gateway_boundary.fixed ] && cp gateway_boundary.fixed /tmp/gb && cp /tmp/gb crates/coglet-hub/tests/support/gateway_boundary.rs
cargo test --no-run --locked -p coglet-hub "$@" >/tmp/build.log 2>&1 || { grep -E '^error' -A10 /tmp/build.log | head -40; exit 1; }
echo built at $SECONDS
grep -oE '/tmp/t/debug/[^)]+' /tmp/build.log > /tmp/bins
rm -rf /tmp/out /tmp/status; mkdir -p /tmp/out; cd crates/coglet-hub
export CARGO_MANIFEST_DIR=$PWD END=$((SECONDS<200 ? 275-SECONDS : 75))
cat /tmp/bins | xargs -P6 -I{} sh -c 'n=$(basename {}); timeout $END {} >/tmp/out/$n.log 2>&1; echo "$n $?" >>/tmp/status'
echo ran at $SECONDS
grep -v ' 0$' /tmp/status
for f in /tmp/out/*.log; do grep -E '^test .* FAILED$' $f; grep -q '^test result' $f || { echo "UNFINISHED $(basename $f): $(grep -c ' ok$' $f) ok"; grep 'running for over' $f | head; }; done | sort
cat /tmp/out/*.log | python3 -c 'import re,sys; r=re.findall(r"^test result: \w+\. (\d+) passed; (\d+) failed",sys.stdin.read(),re.M); print("binaries",len(r),"passed",sum(int(a) for a,b in r),"failed",sum(int(b) for a,b in r))'

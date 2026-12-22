# usage: bash .tmp-run.sh [cargo feature args]
. ./.tmp-env.sh
cargo test --no-run --locked -p coglet-hub "$@" >/tmp/build.log 2>&1 || { grep -E '^error' -A10 /tmp/build.log | head -40; exit 1; }
echo built at $SECONDS
grep -oE '/tmp/t/debug/[^)]+' /tmp/build.log > /tmp/bins
mkdir -p /tmp/out; cd crates/coglet-hub
export CARGO_MANIFEST_DIR=$PWD
cat /tmp/bins | xargs -P6 -I{} sh -c 'n=$(basename {}); timeout $((285-'$SECONDS')) {} >/tmp/out/$n.log 2>&1; echo "$n $?" >>/tmp/status'
echo ran at $SECONDS
awk '$2!=0' /tmp/status
for f in /tmp/out/*.log; do grep -E '^test .* FAILED$' $f; grep -q '^test result' $f || { echo "UNFINISHED $(basename $f): $(grep -c ' ok$' $f) ok"; grep 'running for over' $f | head; }; done
awk '/^test result/{split($0,a," "); p+=a[4]; f+=a[6]} END{print "passed",p,"failed",f}' /tmp/out/*.log

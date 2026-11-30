#!/bin/sh
# Nightly: quiesce -> online backup -> always restart -> isolated restore + replay.
# Never activates a restore. Prunes only archives that passed verification.
# Runs as root (to stop/start the unit); every coglet invocation drops to the
# service account (COGLET_RUN_AS) so SQLite sidecar files keep the right owner.
set -eu
LC_ALL=C
export LC_ALL
COGLET=${COGLET_BIN:-/opt/coglet/bin/coglet}
CONFIG=${COGLET_BACKUP_CONFIG:-/etc/cogletd/backup.json}
ROOT=${COGLET_BACKUP_ROOT:-/var/backups/cogletd}
UNIT=${COGLET_UNIT:-cogletd.service}
KEEP=${COGLET_BACKUP_KEEP:-7}
PREFLIGHT=${COGLET_PREFLIGHT:-/opt/coglet/bin/cogletd-preflight.sh}
# Intentionally unquoted below so a multi-word prefix works; empty means no drop.
AS=${COGLET_RUN_AS-runuser -u cogletd --}

die() {
    echo "cogletd-backup: $1" >&2
    exit 1
}
case $KEEP in '' | *[!0-9]*) die "COGLET_BACKUP_KEEP must be a positive integer" ;; esac
[ "$KEEP" -ge 1 ] || die "COGLET_BACKUP_KEEP must be a positive integer"

# The backup root holds the same private state as the volume it came from.
COGLET_STATE_DIR=$ROOT "$PREFLIGHT" || die "backup root failed the encrypted-storage preflight; daemon untouched"
exec 9>"$ROOT/.lock"
flock -n 9 || die "another backup is running"

# An unmarked archive is a run that was killed before verification: never let it
# stand in for a good one.
for d in "$ROOT"/archive-*; do
    [ -d "$d" ] || continue
    [ -e "$d.verified" ] && continue
    base=${d##*/}
    mv -- "$d" "$ROOT/failed-${base#archive-}"
    [ -e "$d.sha256" ] && mv -- "$d.sha256" "$ROOT/failed-${base#archive-}.sha256"
done

stamp=$(date -u +%Y%m%dT%H%M%SZ)
archive="$ROOT/archive-$stamp"
digest="$ROOT/archive-$stamp.sha256"
restore="$ROOT/verify-$stamp"

state=$(systemctl show -p ActiveState --value "$UNIT" 2>/dev/null || echo unknown)
case $state in
active | activating | reloading) was_active=1 ;;
*) was_active=0 ;;
esac
restarted=0
restart() {
    [ "$restarted" = 0 ] || return 0
    restarted=1
    [ "$was_active" = 1 ] || return 0
    systemctl start "$UNIT"
}
# Whatever happens below (error, TERM, timeout), the daemon is started again.
trap 'restart || { echo "cogletd-backup: FAILED to restart $UNIT" >&2; exit 1; }' EXIT
trap 'exit 143' TERM
trap 'exit 130' INT

if [ "$was_active" = 1 ]; then systemctl stop "$UNIT"; fi
status=0
# shellcheck disable=SC2086
$AS "$COGLET" backup --config "$CONFIG" --output "$archive" --digest-out "$digest" || status=$?
restart || die "FAILED to restart $UNIT after backup"
if [ "$status" != 0 ]; then
    # A partial archive must never be mistaken for (or displace) a good one.
    rm -rf -- "$archive" "$digest"
    die "backup failed ($status); daemon restarted"
fi

# The digest file is the trusted manifest pin for this archive.
# shellcheck disable=SC2086
$AS "$COGLET" verify-backup --archive "$archive" --digest-file "$digest" --restore-root "$restore" || {
    rm -rf -- "$restore"
    mv -- "$archive" "$ROOT/failed-$stamp"
    mv -- "$digest" "$ROOT/failed-$stamp.sha256"
    die "verification FAILED; archive moved to $ROOT/failed-$stamp, older archives retained"
}
# The verification copy holds the same private state: drop it once verified.
rm -rf -- "$restore"
: >"$archive.verified"

# Retention: keep the newest $KEEP verified archives and $KEEP quarantined ones.
prune() {
    pattern=$1
    suffix=$2
    total=0
    for m in "$ROOT"/$pattern; do [ -e "$m" ] && total=$((total + 1)); done
    drop=$((total - KEEP))
    seen=0
    for m in "$ROOT"/$pattern; do
        [ -e "$m" ] || continue
        seen=$((seen + 1))
        [ "$seen" -le "$drop" ] || break
        base=${m%"$suffix"}
        rm -rf -- "$base" "$base.sha256" "$base.verified"
    done
}
prune 'archive-*.verified' .verified
# Quarantined archives are pruned by directory: an interrupted run has no digest.
prune_dirs() {
    total=0
    for m in "$ROOT"/failed-*; do
        [ -d "$m" ] && total=$((total + 1))
    done
    drop=$((total - KEEP))
    seen=0
    for m in "$ROOT"/failed-*; do
        [ -d "$m" ] || continue
        seen=$((seen + 1))
        [ "$seen" -le "$drop" ] || break
        rm -rf -- "$m" "$m.sha256"
    done
}
prune_dirs
echo "cogletd-backup: verified $archive"

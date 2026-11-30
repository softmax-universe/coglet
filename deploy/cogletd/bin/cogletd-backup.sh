#!/bin/sh
# Nightly: quiesce -> online backup -> always restart -> isolated restore + replay.
# Never activates a restore, never deletes an archive before a newer one verified.
set -eu
COGLET=${COGLET_BIN:-/opt/coglet/bin/coglet}
CONFIG=${COGLET_BACKUP_CONFIG:-/etc/cogletd/backup.json}
ROOT=${COGLET_BACKUP_ROOT:-/var/backups/cogletd}
UNIT=${COGLET_UNIT:-cogletd.service}
KEEP=${COGLET_BACKUP_KEEP:-7}

stamp=$(date -u +%Y%m%dT%H%M%SZ)
archive="$ROOT/archive-$stamp"
digest="$ROOT/archive-$stamp.sha256"
restore="$ROOT/verify-$stamp"

was_active=0
if systemctl is-active --quiet "$UNIT"; then was_active=1; fi
restart() {
    if [ "$was_active" = 1 ]; then systemctl start "$UNIT"; fi
}
if [ "$was_active" = 1 ]; then systemctl stop "$UNIT"; fi
# The restart must happen even when the backup fails; its status is kept.
status=0
"$COGLET" backup --config "$CONFIG" --output "$archive" --digest-out "$digest" || status=$?
restart
if [ "$status" != 0 ]; then
    # A partial archive must never be mistaken for (or displace) a good one.
    rm -rf -- "$archive" "$digest"
    echo "cogletd-backup: backup failed ($status); daemon restarted" >&2
    exit "$status"
fi

# The digest file is the trusted manifest pin; keep it off the archive's own tree.
"$COGLET" verify-backup --archive "$archive" --digest-file "$digest" --restore-root "$restore" || {
    rm -rf -- "$restore"
    mv -- "$archive" "$ROOT/failed-$stamp"
    mv -- "$digest" "$ROOT/failed-$stamp.sha256"
    echo "cogletd-backup: verification FAILED; archive moved to $ROOT/failed-$stamp, older archives retained" >&2
    exit 1
}
# The verification copy holds the same private state: drop it once verified.
rm -rf -- "$restore"

# Retention: only complete, verified pairs older than the newest $KEEP are removed.
count=0
for old in $(ls -1d "$ROOT"/archive-????????T??????Z 2>/dev/null | sort -r); do
    count=$((count + 1))
    if [ "$count" -gt "$KEEP" ]; then rm -rf -- "$old" "$old.sha256"; fi
done
echo "cogletd-backup: verified $archive"

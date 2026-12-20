#!/bin/sh
# Encrypted-storage prerequisite for cogletd. Fails closed on any doubt; it never
# creates, mounts, formats or chmods anything.
set -eu
STATE_DIR=${COGLET_STATE_DIR:-/var/lib/cogletd}
STATE_USER=${COGLET_STATE_USER:-cogletd}

fail() {
    echo "cogletd-preflight: $1" >&2
    exit 1
}

[ -d "$STATE_DIR" ] || fail "state directory is missing"
[ ! -L "$STATE_DIR" ] || fail "state directory is a symlink"
[ "$(stat -c %U "$STATE_DIR")" = "$STATE_USER" ] || fail "state directory has the wrong owner"
[ "$(stat -c %a "$STATE_DIR")" = "700" ] || fail "state directory must be mode 0700"
target=$(findmnt -n -o TARGET --target "$STATE_DIR") || fail "cannot resolve the mount"
[ "$target" = "$STATE_DIR" ] || fail "state directory is not its own mount (encrypted volume not mounted)"
source=$(findmnt -n -o SOURCE --target "$STATE_DIR") || fail "cannot resolve the backing device"
types=$(lsblk -s -n -o TYPE "$source" 2>/dev/null) || fail "cannot inspect the backing device"
printf '%s\n' "$types" | grep -qx 'crypt' || fail "backing device is not dm-crypt (LUKS) encrypted"
echo "cogletd-preflight: state volume is a dm-crypt mount owned by $STATE_USER"

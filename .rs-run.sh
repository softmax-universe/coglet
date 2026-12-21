#!/bin/bash
# usage: bash .rs-run.sh '<cargo args>'
bash .rs-setup.sh >/dev/null 2>&1 || { echo SETUP_FAILED; exit 1; }
export PATH=/tmp/rsbin:$PATH
cp .rs-cc.py /tmp/rsbin/cc; chmod +x /tmp/rsbin/cc
G=$(ls -d /nix/store/*-glibc-2.42-84 | head -1)
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/rsbin/cc
export CARGO_TARGET_DIR=/tmp/tgt
export CARGO_HOME=/tmp/cargohome
export CARGO_TERM_COLOR=never
eval "cargo $1"

#!/usr/bin/env python3
"""Select a real wire peer, never emulate protocol replies."""
import os
from pathlib import Path

PATCH_CASES = frozenset(('patch-staging-retry', 'patch-hash-mismatch', 'patch-invalid-signature', 'patch-offset-gap', 'receipt-original-scope', 'receipt-unknown', 'receipt-cross-actor'))
TAIL_CASES = frozenset(('tail-identical-jsonl', 'tail-partial-cursor', 'tail-catch-up', 'tail-above-highwater', 'tail-foreign-actor', 'tail-cumulative-credit', 'tail-wal-reopen', 'tail-scoped-allowed', 'tail-ended-ticket', 'tail-missing-ticket'))
MANAGE_CASES = frozenset(('manage-read-actor-isolation', 'manage-read-ended-ticket', 'manage-read-grant-is-not-write', 'manage-read-missing-ticket', 'manage-read-scoped-allowed', 'manage-status-actor-isolation', 'manage-status-ended-ticket', 'manage-status-missing-ticket', 'manage-status-scoped-allowed', 'manage-write-applied-retry', 'manage-write-path-limits', 'manage-write-stale-snapshot', 'manage-write-wal-reopen', 'manage-write-inbox-protected', 'manage-write-traversal', 'manage-inbox-durable-dedup', 'manage-inbox-conflicting-id'))
ROOT = Path(__file__).resolve().parents[2]
case = os.environ['COGLET_CONFORMANCE_CASE']
peer = 'router2_patch_peer' if case in PATCH_CASES else 'router2_tail_peer' if case in TAIL_CASES else 'router2_manage_peer' if case in MANAGE_CASES else 'router2_conformance_peer'
os.execv(str(ROOT / 'target/debug/examples' / peer), [peer])

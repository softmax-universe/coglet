#!/usr/bin/env python3
"""Select a real wire peer, never emulate protocol replies."""
import os
from pathlib import Path

PATCH_CASES = frozenset(('patch-staging-retry', 'patch-hash-mismatch', 'patch-invalid-signature', 'patch-offset-gap', 'receipt-original-scope', 'receipt-unknown', 'receipt-cross-actor'))
TAIL_CASES = frozenset(('tail-identical-jsonl', 'tail-partial-cursor', 'tail-catch-up', 'tail-above-highwater', 'tail-foreign-actor', 'tail-cumulative-credit', 'tail-wal-reopen', 'tail-scoped-allowed', 'tail-ended-ticket', 'tail-missing-ticket'))
MANAGE_CASES = frozenset(('runtime-alias-pause-cutoff', 'runtime-alias-pause-missing-clock', 'runtime-alias-read-before-cutoff', 'runtime-alias-read-cutoff', 'runtime-alias-read-missing-clock', 'runtime-alias-step-cutoff', 'runtime-alias-step-missing-clock', 'runtime-alias-write-canonical-retry', 'runtime-alias-write-cutoff', 'runtime-alias-write-missing-clock', 'runtime-removed-git-fetch', 'runtime-removed-git-push', 'runtime-removed-git-refs', 'manage-step-requires-pause', 'manage-read-actor-isolation', 'manage-read-ended-ticket', 'manage-read-grant-is-not-write', 'manage-read-missing-ticket', 'manage-read-scoped-allowed', 'manage-status-actor-isolation', 'manage-status-ended-ticket', 'manage-status-missing-ticket', 'manage-status-scoped-allowed', 'manage-write-applied-retry', 'manage-write-path-limits', 'manage-write-stale-snapshot', 'manage-write-wal-reopen', 'manage-write-inbox-protected', 'manage-write-traversal', 'manage-inbox-durable-dedup', 'manage-inbox-conflicting-id'))
REFUSAL_CASES = frozenset(('refusal-removed-before-enroll-git-fetch', 'refusal-removed-before-enroll-git-push', 'refusal-removed-before-enroll-git-refs', 'refusal-removed-enrolled-git-fetch', 'refusal-removed-enrolled-git-push', 'refusal-removed-enrolled-git-refs', 'refusal-version-obsolete-not-consumed', 'refusal-version-obsolete-then-2-0-control', 'refusal-version-reenroll-obsolete'))
NATIVE_CASES = frozenset(('native-pause-single-step', 'native-single-step-requires-pause', 'native-lifecycle-start-stop'))
INSTALLED_CASES = frozenset(('installed-identical-retry', 'installed-successor-catch-up', 'installed-equal-generation-conflict', 'installed-older-generation-conflict'))
ROOT = Path(__file__).resolve().parents[2]
case = os.environ['COGLET_CONFORMANCE_CASE']
peer = 'router2_boundary_peer' if case in ('native-inbox-boundary-queued', 'native-queue-backpressure') else 'router2_action_peer' if case == 'action-expired-current' else 'router2_caps_peer' if case == 'native-start-missing-capability' else 'router2_native_peer' if case in NATIVE_CASES else 'router2_installed_peer' if case in INSTALLED_CASES else 'router2_refusal_peer' if case in REFUSAL_CASES else 'router2_patch_peer' if case in PATCH_CASES else 'router2_tail_peer' if case in TAIL_CASES else 'router2_manage_peer' if case in MANAGE_CASES else 'router2_conformance_peer'
os.execv(str(ROOT / 'target/debug/examples' / peer), [peer])

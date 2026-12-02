#!/usr/bin/env python3
"""Select a real wire peer, never emulate protocol replies."""
import os
from pathlib import Path

PATCH_CASES = frozenset(('patch-staging-retry', 'patch-hash-mismatch', 'patch-invalid-signature', 'patch-offset-gap', 'receipt-original-scope', 'receipt-unknown', 'receipt-cross-actor'))
TAIL_CASES = frozenset(('tail-identical-jsonl', 'tail-partial-cursor', 'tail-catch-up', 'tail-above-highwater', 'tail-foreign-actor', 'tail-cumulative-credit', 'tail-wal-reopen'))
ROOT = Path(__file__).resolve().parents[2]
case = os.environ['COGLET_CONFORMANCE_CASE']
peer = 'router2_patch_peer' if case in PATCH_CASES else 'router2_tail_peer' if case in TAIL_CASES else 'router2_conformance_peer'
os.execv(str(ROOT / 'target/debug/examples' / peer), [peer])

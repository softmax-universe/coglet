#!/usr/bin/env python3
"""Select a real wire peer, never emulate protocol replies."""
import os
from pathlib import Path

PATCH_CASES = frozenset(('patch-staging-retry', 'patch-hash-mismatch', 'patch-invalid-signature', 'patch-offset-gap', 'receipt-original-scope', 'receipt-unknown', 'receipt-cross-actor'))
ROOT = Path(__file__).resolve().parents[2]
case = os.environ['COGLET_CONFORMANCE_CASE']
peer = 'router2_patch_peer' if case in PATCH_CASES else 'router2_conformance_peer'
os.execv(str(ROOT / 'target/debug/examples' / peer), [peer])

#!/usr/bin/env python3
"""Read retained attempts; identify empty capture observations, not physical causes."""
import json
from pathlib import Path

root = Path(__file__).resolve().parents[1]
summary = []
for name in ('route-verified-confirmation-failed', 'volume-guarded-confirmation-failed'):
    rows = [json.loads(s) for s in (root / name / 'runs.jsonl').read_text().splitlines() if s.strip()]
    recoveries = [i for i, r in enumerate(rows) if r.get('route_setter_recoveries')]
    # Ringdown has no exact sample count. Empty envelope implies <=120 retained
    # frames with the unchanged envelope function; do not invent an exact count.
    empty = [i for i, r in enumerate(rows) if r.get('capture_samples') == 0 or
             (r['kind'] == 'ringdown' and r.get('envelope_norm') == [])]
    summary.append(dict(attempt=name, rows=len(rows), recovery_rows_0based=recoveries,
                        empty_capture_rows_0based=empty,
                        empty_after_recovery=[i for i in empty if i - 1 in recoveries],
                        empty_without_preceding_recovery=[i for i in empty if i - 1 not in recoveries]))
print(json.dumps(dict(attempts=summary, causal_mechanism_established=False), indent=2, sort_keys=True))

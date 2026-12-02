#!/usr/bin/env python3
"""Reproduce run4ef6253b; missing observations never count as route clearance."""
import hashlib
import json
from pathlib import Path

root = Path(__file__).resolve().parent / 'run4ef6253b'
manifest = json.loads((root / 'normal-path-run4ef6253b-manifest.json').read_text())
for name, digest in manifest.items():
    assert hashlib.sha256((root / name).read_bytes()).hexdigest() == digest, name
run = root / 'normal-path-run4ef6253b'
def read(name):
    return json.loads((run / name).read_text())
def rows(name):
    return [json.loads(line) for line in (run / name).read_text().splitlines()]
life = rows('diagnostic/lifecycle.jsonl')
observed = [row for row in life if row['status'] == 'observed']
events = rows('stderr.txt')
routes = rows('process-routes.jsonl')
samples = rows('inventory-samples.jsonl')
starts = [row for row in events if row.get('stage') == 'after-start']
destroys = [row for row in events if row.get('kind') == 'face-audio-owned-route-destroy']
assert len(observed) == 2 and life[-1]['status'] == 'diagnostic-complete'
assert len(starts) == len(destroys) == 2
assert not routes  # Preserve the actual incomplete observation; do not fabricate samples.
print(json.dumps(dict(
    manifest_files_verified=len(manifest), observed_cycles=len(observed),
    captured_frames=[row['progress']['captured_frames'] for row in observed],
    starved_cycles=life[-1]['starved_cycles'], recovery_cycles=life[-1]['recovery_cycles'],
    retained_start_aggregates=[row['output']['device'] for row in starts],
    destroy_receipts=[dict(device=row['device'], status=row['status']) for row in destroys],
    process_route_samples=len(routes), inventory_samples=len(samples),
    inventory_device_sets=sorted({tuple(sorted(d['id'] for d in row['inventory'])) for row in samples}),
    private_aggregate_presence_observed=any(d['id'] in {row['device'] for row in destroys}
        for sample in samples for d in sample['inventory']),
    defaults_unchanged=read('defaults-before.json') == read('defaults-after.json'),
    uid_inventory_unchanged=read('device-inventory-before.json') == read('device-inventory-after.json'),
    volume_before_after=read('volume-before-after.json'),
    conclusion='INCOMPLETE: physical running route not verified; global inventories never expose private aggregates',
    acoustic_acceptance=False, merge_clearance=False), indent=2))

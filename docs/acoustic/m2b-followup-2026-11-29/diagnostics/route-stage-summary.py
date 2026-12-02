#!/usr/bin/env python3
"""Reproduce bounded two-cycle route localization; no hardware/audio calls."""
import collections
import hashlib
import json
from pathlib import Path

root = Path(__file__).resolve().parent / 'run3cfe8ab9'
manifest_path = root / 'sha256.json'
manifest = {}
if manifest_path.exists():
    manifest = json.loads(manifest_path.read_text())
    for name, digest in manifest.items():
        assert hashlib.sha256((root / name).read_bytes()).hexdigest() == digest, name
out = root / 'route-stage-run3cfe8ab9'
rows = [json.loads(x) for x in (out / 'process-routes.jsonl').read_text().splitlines()]
active = [x for x in rows if x['running_output'] == [0, 1]]
stages = [json.loads(x) for x in (out / 'stderr.txt').read_text().splitlines() if x.startswith('{')]
inventory = json.loads((out / 'device-inventory-after.json').read_text())
uid_ids = {x['uid'][1]: x['id'] for x in inventory if x['uid'][0] == 0}
lg = uid_ids['1E6DE476-0000-0000-0A1D-0104B5502278']
usb = uid_ids['AppleUSBAudioEngine:Unknown Manufacturer:Unknown USB Audio Device:9EDD88D0:3']
mini = uid_ids['BuiltInSpeakerDevice']
assert len(rows) == 36 and len(active) == 30
assert all(x['output_devices'] == [0, [mini]] and x['input_devices'] == [0, [usb]] for x in active)
selected = [x for x in stages if x['stage'] == 'after-output-selection']
materialized = [x for x in stages if x['stage'] == 'after-input-node']
started = [x for x in stages if x['stage'] == 'after-start']
assert len(selected) == len(materialized) == len(started) == 2
for before, after, running in zip(selected, materialized, started):
    assert before['output'] == {'device': lg, 'status': 0, 'bytes': 4}
    assert after['input'] == after['output']
    assert after['output']['device'] != lg
    assert after['output'] == running['output'] and running['running']
life = [json.loads(x) for x in (out / 'diagnostic/lifecycle.jsonl').read_text().splitlines()]
observed = [x for x in life if x['status'] == 'observed']
assert len(observed) == 2 and life[-1]['status'] == 'diagnostic-complete'
assert all(not x['starved'] and not x['route_setter_recoveries'] for x in observed)
receipt = json.loads((root / 'route-stage-run3cfe8ab9-binary-correspondence.json').read_text())
assert receipt['matching_sections'] == len(receipt['sections']) == 37
print(json.dumps(dict(
    manifest_files=len(manifest) if manifest_path.exists() else None,
    observer_samples=len(rows), active_output_samples=len(active),
    active_output_counts=dict(collections.Counter(str(x['output_devices'][1]) for x in active)),
    cycles=len(observed), minimum_captured_frames=min(x['progress']['captured_frames'] for x in observed),
    first_reversion_stage='after-input-node', physical_output='Mac mini Speakers, NOT requested LG',
    proof_status='FAILED; this diagnostic is not acoustic acceptance'), indent=2))

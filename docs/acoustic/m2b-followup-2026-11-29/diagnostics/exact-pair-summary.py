#!/usr/bin/env python3
"""Reproduce the bounded signed exact-pair experiment, not acoustic acceptance."""
import hashlib
import json
from pathlib import Path

root = Path(__file__).resolve().parent / 'rune1c0eda3'
manifest = json.loads((root / 'sha256.json').read_text())
for name, expected in manifest.items():
    assert hashlib.sha256((root / name).read_bytes()).hexdigest() == expected, name
out = root / 'exact-pair-rune1c0eda3'
rows = [json.loads(line) for line in (out / 'process-routes.jsonl').read_text().splitlines()]
active = [r for r in rows if r['running_output'] == [0, 1]]
assert active and all(r['input_devices'] == [0, [94]] and r['output_devices'] == [0, [79]] for r in active)
life = [json.loads(line) for line in (out / 'diagnostic/lifecycle.jsonl').read_text().splitlines()]
cycles = [r for r in life if r['status'] == 'observed']
assert len(cycles) == 2 and {r['index'] for r in cycles} == {0, 1}
assert life[-1]['status'] == 'diagnostic-complete'
assert not any(r['starved'] or r['route_setter_recoveries'] for r in cycles)
before = json.loads((out / 'device-inventory-before.json').read_text())
after = json.loads((out / 'device-inventory-after.json').read_text())
assert before == after
assert json.loads((out / 'defaults-before.json').read_text()) == json.loads((out / 'defaults-after.json').read_text())
assert json.loads((out / 'volume-before-after.json').read_text()) == ['35', '35']
receipt = json.loads((root / 'exact-pair-preflight-rune1c0eda3/binary-correspondence.json').read_text())
assert receipt['matching_sections'] == len(receipt['sections']) == 37
print(json.dumps(dict(manifest_files=len(manifest), samples=len(rows), active_output_samples=len(active),
                      exact_pids=sorted({r['pid'] for r in rows}),
                      measured_frames=[r['progress']['captured_frames'] for r in cycles],
                      retained_private_devices=[json.loads(line)['output']['device'] for line in (out / 'stderr.txt').read_text().splitlines()
                                                if json.loads(line)['stage'] == 'after-start'],
                      defaults_and_volume_unchanged=True,
                      limit='soundless diagnostic only; no per-cycle destruction proof or acoustic/AEC acceptance'), indent=2))

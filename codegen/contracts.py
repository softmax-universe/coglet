"""Explicit, exhaustive classification of schema files and fixture families."""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


TARGETS = ('rust', 'swift', 'go', 'python')


def entries(root=ROOT):
    def unique(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError(f'duplicate contract: {key}')
            result[key] = value
        return result

    contracts = json.loads((root / 'codegen/contracts.json').read_text(), object_pairs_hook=unique)
    if not isinstance(contracts, dict) or not contracts:
        raise ValueError('contracts must be a nonempty object')
    for name, entry in contracts.items():
        if isinstance(entry, str):
            entry = {'mode': entry, 'targets': list(TARGETS)}
        if (not isinstance(entry, dict) or set(entry) != {'mode', 'targets'}
                or entry['mode'] not in ('generated', 'draft-validated')):
            raise ValueError('unknown contract classification')
        targets = entry['targets']
        if (not isinstance(targets, list) or not targets
                or any(t not in TARGETS for t in targets) or len(set(targets)) != len(targets)):
            raise ValueError(f'invalid contract targets: {name}')
        contracts[name] = entry
    paths = [*(root / 'spec/messages').glob('*.cddl'), *(root / 'spec').glob('*.cddl')]
    schemas = {p.stem for p in paths}
    if len(schemas) != len(paths):
        raise ValueError('ambiguous CDDL contract stem')
    fixture_root = root / 'spec/fixtures'
    families = {p.name for p in fixture_root.iterdir() if p.is_dir()}
    for label, discovered in [('schemas', schemas), ('fixtures', families)]:
        if discovered != set(contracts):
            raise ValueError(f'unclassified or stale {label}: {sorted(discovered ^ set(contracts))}')
    if list(fixture_root.glob('*.json')):
        raise ValueError('unclassified root fixture files')
    for name in contracts:
        if not list((fixture_root / name).rglob('*.json')):
            raise ValueError(f'empty fixture family: {name}')
    return contracts


def load(root=ROOT):
    return {name: entry['mode'] for name, entry in entries(root).items()}


def selected(entry, target):
    if target is not None and target not in TARGETS:
        raise ValueError(f'unknown target: {target}')
    return entry['mode'] == 'generated' and (target is None or target in entry['targets'])


def schema_paths(root=ROOT, target=None):
    contracts = entries(root)
    return sorted(p for directory in (root / 'spec', root / 'spec/messages')
                  for p in directory.glob('*.cddl') if selected(contracts[p.stem], target))


def fixture_paths(root=ROOT, target=None):
    return sorted(p for name, entry in entries(root).items() if selected(entry, target)
                  for p in (root / 'spec/fixtures' / name).rglob('*.json'))

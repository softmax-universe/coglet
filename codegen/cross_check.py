"""Cross-check generated CDDL validation against independently executed schemas."""
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
import json
import os
from pathlib import Path
import sys


import cbor2
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

from fixtures import cases as load_cases, shape_valid
from contracts import schema_paths, fixture_paths
from cddl import parse_files

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'spec/tests'))
from reference_cddl import Schema, ValidationError
sys.path.insert(0, str(ROOT / 'sdk/surface-python'))
from coglet_surface.codec import validate

_WORKER_STATE = None


def _init_worker(cddl, schemas):
    global _WORKER_STATE
    registry = Registry().with_resources((s['$id'], Resource.from_contents(s)) for s in schemas)
    definitions = {}
    for schema in schemas:
        for name in schema.get('$defs', {}):
            definitions[name] = schema
    rules = parse_files({p.stem: p.read_text() for p in schema_paths(ROOT)})
    _WORKER_STATE = (cddl, registry, definitions, rules)


def _check_rule_group(rule_items):
    """Validate all fixtures for one rule, reusing its compiled CDDL and JSON Schema."""
    rule, items = rule_items
    cddl, registry, definitions, rules = _WORKER_STATE
    schema = definitions[rule]
    selected = {'$schema': schema['$schema'], '$ref': schema['$id'] + '#/$defs/' + rule}
    js_validator = Draft202012Validator(selected, registry=registry)
    cd_validator = Schema(f'fixture = {rule}\n' + cddl)
    count = semantic = 0
    for path_str, case in items:
        js = js_validator.is_valid(case['value'])
        try:
            cd_validator.validate_cbor(cbor2.dumps(case['value']))
            cd = True
        except ValidationError:
            cd = False

        try:
            validate(rule, case['value'], schema=rules)
            generated = True
        except ValueError:
            generated = False
        semantic += bool(case.get('semantic'))
        if (js, cd, generated) != (shape_valid(case),) * 3:
            raise AssertionError(f'{path_str}:{case["name"]}: JSON={js}, CDDL={cd}, generated={generated}')
        count += 1
    return count, semantic


def main():
    paths = schema_paths(ROOT)
    cddl = '\n'.join(p.read_text() for p in paths)
    schemas = [json.loads(p.with_suffix('.schema.json').read_text()) for p in paths]
    definitions = {}
    for schema in schemas:
        Draft202012Validator.check_schema(schema)
        for name in schema.get('$defs', {}):
            if name in definitions:
                raise ValueError('ambiguous JSON Schema definition: ' + name)
            definitions[name] = schema
    grouped = defaultdict(list)
    skipped = 0
    for path in fixture_paths(ROOT):
        cases = load_cases(path)
        if cases is None:
            skipped += 1
            continue
        for case in cases:
            if 'valid' not in case:
                continue
            rule = case['type']
            if rule not in definitions:
                raise KeyError(rule)
            grouped[rule].append((str(path), case))
    if not grouped:
        raise AssertionError('no semantic fixtures found')
    # Process heaviest rules first so parallel workers finish evenly.
    work = sorted(grouped.items(), key=lambda kv: (-len(kv[1]), kv[0]))
    workers = min(os.cpu_count() or 1, 8, len(work))
    count = semantic = 0
    if workers <= 1:
        _init_worker(cddl, schemas)
        for item in work:
            c, s = _check_rule_group(item)
            count += c
            semantic += s
    else:
        with ProcessPoolExecutor(
            max_workers=workers,
            initializer=_init_worker,
            initargs=(cddl, schemas),
        ) as pool:
            for c, s in pool.map(_check_rule_group, work):
                count += c
                semantic += s
    print(f'cross-check: {count} fixtures agree across independent Ruby CDDL, JSON Schema and generated validator; {semantic} protocol-semantic, {skipped} semantic-vectors-v1 files skipped; no expected-result fallback')


if __name__ == '__main__':
    main()

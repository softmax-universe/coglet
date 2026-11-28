"""Reviewed Baby Bear product-catalog digest pins (ADR-0022: Baby Bear owns the bytes, Coglet pins digests).

The registry is data only. It never provisions a catalog or grants runtime authority. Byte
verification against a Baby Bear checkout is opt-in (BABYBEAR_CHECKOUT) because the product
repository is separate and private; the shape and loader-refusal tests always run.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

import pytest

from coglet_surface.catalog import TrustedExtensionCatalog

REGISTRY = Path(__file__).with_name('babybear_product_pins.json')
SHA = re.compile('[0-9a-f]{64}')
SECTIONS = ('catalogs', 'messages', 'policies', 'manifests')


def registry():
    def pairs(items):
        out = {}
        for key, value in items:
            assert key not in out, 'duplicate registry key'
            out[key] = value
        return out
    return json.loads(REGISTRY.read_text('utf-8'), object_pairs_hook=pairs)


def test_registry_is_closed_and_pins_are_lowercase_sha256():
    reg = registry()
    assert set(reg) == {'version', 'source_repository', 'source_commit', *SECTIONS}
    assert reg['version'] == 1 and reg['source_repository'] == 'softmax-universe/babybear'
    assert re.fullmatch('[0-9a-f]{40}', reg['source_commit'])
    seen = []
    for section in SECTIONS:
        assert reg[section], section
        for path, pin in reg[section].items():
            assert re.fullmatch(r'(?:coglets/catalogs|spec/products/babybear)/[a-z0-9-]+\.json', path)
            assert SHA.fullmatch(pin)
            seen.append(path)
    assert len(seen) == len(set(seen))
    assert len(reg['catalogs']) == 6 and len(reg['messages']) == 2 and len(reg['policies']) == 1 and len(reg['manifests']) == 2
    assert all(p.startswith('coglets/catalogs/') for p in reg['catalogs'])
    assert all(p.startswith('spec/products/babybear/') for p in reg['messages'])


def test_pin_is_exact_byte_digest_not_a_computed_pin():
    raw = b'{"version":1}'
    wrong = hashlib.sha256(raw + b' ').hexdigest()
    for pin in (wrong, wrong.upper(), wrong[:-1], ''):
        with pytest.raises(ValueError):
            TrustedExtensionCatalog.from_pinned_bytes(raw, pin)


def test_pinned_catalogs_are_distinct():
    pins = list(registry()['catalogs'].values())
    assert len(pins) == len(set(pins))


@pytest.mark.skipif(not os.environ.get('BABYBEAR_CHECKOUT'), reason='needs a Baby Bear checkout containing source_commit')
def test_pins_match_baby_bear_bytes_and_catalogs_load():
    reg = registry()
    root = os.environ['BABYBEAR_CHECKOUT']

    def committed(path):
        return subprocess.run(['git', '-C', root, 'show', f"{reg['source_commit']}:{path}"],
                              check=True, capture_output=True).stdout
    for section in SECTIONS:
        for path, pin in reg[section].items():
            assert hashlib.sha256(committed(path)).hexdigest() == pin, path
    for path, pin in reg['catalogs'].items():
        cat = TrustedExtensionCatalog.from_pinned_bytes(committed(path), pin)
        assert cat.sha256 == pin and cat.artifact['namespace'] == 'babybear'
    pinned = {p: d for s in ('catalogs', 'messages', 'policies') for p, d in reg[s].items()}
    listed = {}
    for manifest in reg['manifests']:
        listed.update(json.loads(committed(manifest))['files'])
    assert {p: d for p, d in listed.items() if p.endswith('.json')} == pinned

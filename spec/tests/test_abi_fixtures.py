"""Pin every removed spec view and verify generation has no file writes."""
import hashlib
import json
from pathlib import Path
import unittest
from unittest.mock import patch
from abi_fixtures import fixture, GENERATED

PINS = {'semantic-cases.fixture': 'cba340b1caec16424a91acc0ced758d0b15df8c28e5048fe450037bb2736120a', 'llm-reply-trace.fixture': 'bd524743ccff69e308c2b7280849c7f40d44b15442548e529fd3e4a3ba24f283', 'trace-cases.fixture': 'f30da23b2b41f38c78dcdb533330bd7203cb0a131c47bc579323dd1f04e12471', 'provenance-cases.fixture': '995e0cadfc0b57eecb99699246e672e9c9df45546ecd496f21e8cd30c60e9283', 'boundary-receipts.fixture': '01c28f7ba624232d3a7130029db6063c68d35b40fb85d586cdc5a53741204163', 'heard-archive.fixture': '668190ab6129b6f565913af65fff94e2cf85e98eed55eb10781f16ec49af5664'}


class AbiFixtures(unittest.TestCase):
    def test_original_values_without_writes(self):
        self.assertEqual(set(PINS), GENERATED)
        with patch.object(Path, 'write_text', side_effect=AssertionError('fixture generation wrote a file')), patch.object(Path, 'write_bytes', side_effect=AssertionError('fixture generation wrote a file')):
            for name, digest in PINS.items():
                with self.subTest(name=name):
                    value = fixture(name)
                    raw = json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=False).encode()
                    self.assertEqual(hashlib.sha256(raw).hexdigest(), digest)
                    value.clear()
                    self.assertTrue(fixture(name))

    def test_unknown_view_refused(self):
        with self.assertRaises(KeyError):
            fixture('missing.fixture')

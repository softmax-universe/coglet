"""Pin removed timeline JSON values; generation must not touch the checkout."""
import hashlib
import json
import unittest
from abi_timelines import timeline
from build_boundary_receipts import generate
from build_manifest_admission import cases
from build_mc_contracts import outputs

PINS = {'boundary-receipts-timeline.fixture': '661b26c6501ce4db2eb0db137b7cbd3f3fdb13388bc935dd7c683e5d47f8b081', 'manifest-admission-timeline.fixture': 'cedee2c308af8f4e938892eabe6f275d3eec85c27c039a1e856fe7acddf45cc6', 'heard-archive-timeline.fixture': '0f7fb3b124ae14bb791015a8c0077874352f60a9c8c1e7a13a34d215c7f81b67', 'provenance-timeline.fixture': '484af62c137f6cf2358807b5e2f303c2b738962f4fccc199ab6c82ca75d39e46', 'cases-timeline.fixture': '287c45c2d66529bdc55771f6754a44013ac792b11dd1088cbc66d9dfa0718026', 'admission-timeline.fixture': 'ea65cb188fa6e29bea7bf38c4939d389494c5ba796bbcc940c4cb4ee764b4eb6'}


class AbiTimelines(unittest.TestCase):
    def test_original_values(self):
        extra = {'boundary-receipts': generate(False)[1],
                 'manifest-admission': cases(),
                 'heard-archive': outputs()['spec/fixtures/abi/heard-archive-timeline.fixture']}
        for filename, digest in PINS.items():
            name = filename.removesuffix('-timeline.fixture')
            value = extra[name] if name in extra else timeline(name)
            raw = json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=False).encode()
            self.assertEqual(hashlib.sha256(raw).hexdigest(), digest, filename)

"""The guest advertises exactly the production maker tool schema."""
import json
import unittest
from pathlib import Path
from maker import TOOLS


class GuestTools(unittest.TestCase):
    def test_schema_parity(self):
        path = Path(__file__).resolve().parents[2] / 'surfaces/browser-runtime/guests/avatar-tools.json'
        expected = [{'type': 'function', 'function': {
            'name': t['name'], 'description': t['description'], 'parameters': t['inputSchema']}}
            for t in TOOLS]
        self.assertEqual(json.loads(path.read_text()), expected)

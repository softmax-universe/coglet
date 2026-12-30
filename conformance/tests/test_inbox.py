"""Inbox wire fixtures are portable data, exercised by the existing harness."""
import asyncio
import json
from pathlib import Path
import sys
import unittest

CONF = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(CONF))
from harness import run_case, validate_case  # noqa: E402
from wire import decode, encode  # noqa: E402


class InboxWireTests(unittest.TestCase):
    def test_goldens_do_not_add_an_unclassified_codegen_family(self):
        # Validate the real tree, not just a synthetic registry. Handwritten kind
        # goldens must not break generated SDK discovery in any target language.
        sys.path.insert(0, str(CONF.parent / 'codegen'))
        from contracts import entries, fixture_paths
        self.assertTrue(entries(CONF.parent))
        golden = CONF.parent / 'spec/user-inbox/wire.json'
        self.assertTrue(golden.is_file())
        self.assertNotIn(golden, fixture_paths(CONF.parent))

    def test_goldens_and_suite_coverage(self):
        fixtures = json.loads((CONF.parent / 'spec/user-inbox/wire.json').read_text())
        for fixture in fixtures:
            raw = bytes.fromhex(fixture['cbor_hex'])
            self.assertEqual(decode(raw), fixture['value'])
            self.assertEqual(encode(fixture['value']), raw)
        cases = json.loads((CONF / 'inbox/cases.json').read_text())
        ops = set()
        for case in cases:
            validate_case(case)
            for step in case['steps']:
                if 'send' in step:
                    ops.add(step['send']['body']['query']['op'])
                    if not case.get('fixtures'):
                        self.assertIn(step['send'], [f['value'] for f in fixtures])
        self.assertEqual(ops, {'put', 'get', 'list', 'remove', 'get_rules', 'set_rules'})

    def test_echo_is_not_an_inbox(self):
        case = json.loads((CONF / 'inbox/cases.json').read_text())[0]
        impl = dict(name='echo-negative', transport='stdio', suites=['inbox'],
                    command=[sys.executable, str(CONF / 'loopback.py')])
        result = asyncio.run(run_case(impl, 'inbox', case))
        self.assertIsNotNone(result[3], result)


if __name__ == '__main__':
    unittest.main()

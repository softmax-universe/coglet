#!/usr/bin/env python3
"""Controls for the ticket/scope tail cases; independent of the Rust peer."""
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
spec = importlib.util.spec_from_file_location('tail_gen', HERE / 'generate_router2_tail_cases.py')
assert spec is not None and spec.loader is not None
gen = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gen)


def case(name):
    return json.loads((ROOT / f'conformance/hub2/{name}.json').read_text())


def ops(body):
    """Split a schedule into (request, [following match steps])."""
    out = []
    for step in body['steps']:
        if 'send' in step and 'method' in step['send']:
            out.append((step['send'], []))
        elif 'match' in step:
            out[-1][1].append(step['match'])
    return out


class TailTicketCases(unittest.TestCase):
    def test_generated_files_are_reproducible(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(gen, 'ROOT', Path(tmp)):
            gen.generate()
            for path in Path(tmp).rglob('*.json'):
                rel = path.relative_to(tmp)
                self.assertEqual(path.read_bytes(), (ROOT / rel).read_bytes(), str(rel))

    def test_ticket_identities_are_distinct_and_bound_to_the_original_scopes(self):
        expected = json.loads((ROOT / 'crates/coglet-runtime/examples/support/router2-tail-expected.json').read_text())
        tickets = expected['tickets']
        self.assertEqual(len(set(tickets.values())), 3)
        allowed = ops(case('tail-scoped-allowed'))
        self.assertEqual(allowed[0][0]['context'], dict(actor=gen.TARGET, ticket=tickets['allowed']))
        # The allowed ticket is not a bearer token for the hub actor.
        self.assertEqual(allowed[1][0]['context'], dict(actor=gen.ACTOR, ticket=tickets['allowed']))
        self.assertEqual(allowed[1][1][0]['error.code'], 'permission_denied')
        ended = ops(case('tail-ended-ticket'))
        self.assertEqual(ended[0][0]['context'], dict(actor=gen.TARGET, ticket=tickets['ended']))
        missing = ops(case('tail-missing-ticket'))
        self.assertEqual(missing[0][0]['context'], dict(actor=gen.TARGET))  # key absent, not null/empty
        self.assertNotIn(tickets['other_actor'], json.dumps([case(n) for n in (
            'tail-scoped-allowed', 'tail-ended-ticket', 'tail-missing-ticket')]))

    def test_denials_are_single_error_frames_with_positive_controls(self):
        full = bytes.fromhex(json.loads((ROOT / 'crates/coglet-runtime/examples/support/router2-tail-expected.json').read_text())['bytes_hex'])
        for name in ('tail-ended-ticket', 'tail-missing-ticket'):
            requests = ops(case(name))
            denied, control = requests
            self.assertEqual([m.get('error.code') for m in denied[1]], ['permission_denied'], name)
            self.assertFalse(any(m.get('type') == 'log' for m in denied[1]), name)
            # No credit is sent to a denied operation: nothing may be disclosed even if asked.
            steps = case(name)['steps']
            self.assertEqual([s['send'].get('type') for s in steps[:1]], [None], name)
            self.assertEqual(steps[1]['match']['error.code'], 'permission_denied', name)
            # Positive control: legitimate unticketed hub authority reads every original byte.
            self.assertEqual(control[0]['context'], dict(actor=gen.ACTOR), name)
            data = b''.join(bytes.fromhex(m['hex']) for m in control[1] if m.get('type') == 'log')
            self.assertEqual(data, full, name)
            self.assertEqual(control[1][-1]['result'], dict(next_offset=len(full)), name)

    def test_mutated_schedules_would_be_caught_by_these_controls(self):
        body = case('tail-ended-ticket')
        leak = json.loads(json.dumps(body))
        leak['steps'][1]['match'] = {'type': 'log', 'correlation_id': gen.cid(28)}
        self.assertNotEqual(ops(leak)[0][1], ops(body)[0][1])
        self.assertFalse(any('error.code' in m for m in ops(leak)[0][1]))


if __name__ == '__main__':
    unittest.main()

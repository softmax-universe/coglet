"""Negative controls for the common control/retry oracle (not wire proof)."""
from copy import deepcopy
from typing import Any
import unittest
from common_wire import run


class OraclePeer:
    def __init__(self, mutation=None):
        self.mutation = mutation
        self.frames: list[dict[str, Any]] = [{'type': 'grants'}]
        self.current = dict(kind='text', value='original')
        self.originals = {}
        self.count = 0

    def wait(self, predicate):
        result = predicate(self.frames)
        assert result, 'oracle fixture has no matching response'
        return result

    def read(self, operation, args):
        return dict(controls=[dict(id='settings.search', value=deepcopy(self.current))])

    def send(self, command):
        self.count += 1
        identity = command['id']
        if command['kind'] == 'act':
            self.originals[identity] = deepcopy(command)
            self.current = dict(kind='text', value=command['args']['value'])
            self.publish()
            if self.mutation == 'duplicate_initial_event':
                self.publish()
        elif command['kind'] == 'retry' and self.mutation == 'reapply':
            self.current = dict(kind='text', value=self.originals[identity]['args']['value'])
        self.frames += [dict(type='accept', body=dict(id=identity, accepted=True)),
            dict(type='event', body=dict(kind='action.outcome', payload=dict(id=identity, status='succeeded')))]

    def publish(self):
        self.frames.append(dict(type='event', body=dict(kind='softmax.app.control_changed',
            payload=dict(window='settings', control='settings.search', value=deepcopy(self.current)))))

    def terminal(self, identity, after=0):
        return next(f for f in self.frames[after:] if f.get('type') == 'event'
                    and f['body'].get('kind') == 'action.outcome' and f['body']['payload']['id'] == identity)

    def receipts(self, identity):
        return ([f['body'] for f in self.frames if f.get('type') == 'accept' and f['body']['id'] == identity],
                [f['body']['payload'] for f in self.frames if f.get('type') == 'event'
                 and f['body'].get('kind') == 'action.outcome' and f['body']['payload']['id'] == identity])

    def close(self):
        pass


class ControlOracleTests(unittest.TestCase):
    def test_retry_reapplication_and_duplicate_publications_fail(self):
        scenario = dict(version=1, name='softmax_app_controls_common_wire', steps=[
            dict(kind='change_control', window='settings', control='settings.search',
                 verb='type_text', values=[dict(kind='text', value='changed')]),
            dict(kind='retry_last_action')])
        self.assertEqual(run(OraclePeer(), scenario)['status'], 'passed')
        for mutation, message in [('reapply', 'retry reapplied'),
                                  ('duplicate_initial_event', 'publication multiplicity')]:
            with self.subTest(mutation=mutation), self.assertRaisesRegex(AssertionError, message):
                run(OraclePeer(mutation), scenario)


if __name__ == '__main__':
    unittest.main()

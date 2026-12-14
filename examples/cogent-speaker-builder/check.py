#!/usr/bin/env python3
"""Offline composition validation and wake-plan replay; not a runtime scheduler."""
import copy
import json
from pathlib import Path
import unittest

from jsonschema import Draft202012Validator
from referencing import Registry, Resource

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
HOUR = 3_600_000_000  # logical microseconds; epoch is a UTC hour boundary
SOURCE = 'surface:' + 'e' * 64
WORLD = 'surface:' + 'f' * 64
GUESTS = dict(speaker='coglets/speech-echo', builder='coglets/fast-loop-work',
              narrator='coglets/counter', policy='coglets/fast-loop')

# Frozen synthetic recording of admitted adapter inputs, not a captured live run
# or an ABI step-record. At 1h speech arrives while builder work is outstanding.
TRACE = {
    'start': 0, 'end': 2 * HOUR,
    'events': [
        {'at': 1, 'source': SOURCE, 'event': 'intent.assign'},
        {'at': 2, 'source': WORLD, 'event': 'counter.state'},
        {'at': HOUR - 1, 'source': SOURCE, 'event': 'speech.partial'},
        {'at': HOUR, 'source': SOURCE, 'event': 'speech.end'},
        {'at': HOUR, 'source': SOURCE, 'event': 'counter.state'},  # wrong source
        {'at': HOUR + 1, 'source': WORLD, 'event': 'counter.state'},
        {'at': 2 * HOUR, 'source': SOURCE, 'event': 'speech.end'},
    ],
}
# (logical time, target, event, cause). A literal oracle, never regenerated.
EXPECTED = [
    (1, 'builder', 'intent.assign', 'event:0'),
    (2, 'policy', 'counter.state', 'event:1'),
    (HOUR, 'speaker', 'speech.end', 'event:3'),
    (HOUR, 'narrator', 'test.echo', 'cron'),
    (HOUR + 1, 'policy', 'counter.state', 'event:5'),
    (2 * HOUR, 'speaker', 'speech.end', 'event:6'),
    (2 * HOUR, 'narrator', 'test.echo', 'cron'),
]


def require(condition, message):
    if not condition:
        raise ValueError(message)


def closed(value, keys):
    require(isinstance(value, dict) and set(value) == set(keys), 'unexpected fields')


def validator():
    # Only checked-in resources; no network resolver or retrieval fallback.
    schemas = [json.loads(path.read_text()) for path in
               (ROOT / 'spec').rglob('*.schema.json')]
    registry = Registry().with_resources(
        (s['$id'], Resource.from_contents(s)) for s in schemas if '$id' in s)
    schema = json.loads((ROOT / 'spec/manifest.schema.json').read_text())
    Draft202012Validator.check_schema(schema)
    return Draft202012Validator(schema, registry=registry)


def validate(config):
    closed(config, ('version', 'coglets', 'wakes'))
    require(type(config['version']) is int and config['version'] == 1, 'version')
    closed(config['coglets'], GUESTS)
    ids = set()
    check = validator()
    for role, entry in config['coglets'].items():
        closed(entry, ('guest', 'manifest', 'grants'))
        require(entry['guest'] == GUESTS[role], 'guest source')
        require((ROOT / entry['guest'] / 'src/lib.rs').is_file(), 'missing guest')
        check.validate(entry['manifest'])
        man = entry['manifest']
        require(man['id'] not in ids, 'duplicate coglet id')
        ids.add(man['id'])
        grants = entry['grants']
        require(isinstance(grants, list) and all(isinstance(g, str) for g in grants),
                'operation grants')
        require(len(grants) == len(set(grants)), 'duplicate grant')
        require(set(grants) == set(man['subscriptions'] + man['required_capabilities']),
                'exact operation grants')
        # Existing guests with manifests keep their exact budgets/operations.
        # Counter is identity-independent; give narrator a distinct instance ID.
        if role != 'speaker':
            original = json.loads((ROOT / entry['guest'] / 'manifest.json').read_text())
            if role == 'narrator':
                original['id'] = man['id']
            require(original == man, 'guest manifest drift')
        else:
            require(man['id'] == 'coglet:' + 'a' * 64, 'speaker guest identity')
            require(man['subscriptions'] == ['speech.end'] and
                    man['required_capabilities'] == ['speech.speak_chunk'] and
                    man['exclusive_outputs'] == [], 'speaker operations')
    require(isinstance(config['wakes'], list) and config['wakes'], 'wakes')
    seen = set()
    for wake in config['wakes']:
        require(isinstance(wake, dict), 'wake object')
        closed(wake, ('target', 'event', 'source', 'cron') if 'cron' in wake else
               ('target', 'event', 'source'))
        require(wake['target'] in GUESTS, 'wake target')
        require(wake['source'] in (SOURCE, WORLD), 'adapter source pin')
        man = config['coglets'][wake['target']]['manifest']
        require(wake['event'] in man['subscriptions'], 'unsubscribed wake')
        require(not wake['event'].startswith('runtime.'), 'reserved runtime wake')
        if 'cron' in wake:
            require(wake['cron'] == '0 * * * *', 'only hourly UTC cron supported')
        key = tuple(sorted(wake.items()))
        require(key not in seen, 'duplicate wake')
        seen.add(key)


def replay(config, trace):
    """Replay the finite (start,end] window. Ties use wake declaration order.

    Cron is a local adapter input plan, not a guest timer or remote runtime event.
    The caller supplies logical time; neither wall clock nor host environment is read.
    """
    validate(config)
    closed(trace, ('start', 'end', 'events'))
    start, end = trace['start'], trace['end']
    require(type(start) is int and type(end) is int and 0 <= start <= end, 'window')
    require(end - start <= 24 * HOUR, 'bounded replay window')
    require(isinstance(trace['events'], list) and len(trace['events']) <= 1024, 'events')
    previous = start
    for event in trace['events']:
        closed(event, ('at', 'source', 'event'))
        require(type(event['at']) is int and start < event['at'] <= end and
                event['at'] >= previous, 'event time/order')
        require(event['source'] in (SOURCE, WORLD), 'unknown adapter')
        require(isinstance(event['event'], str) and
                not event['event'].startswith('runtime.'), 'reserved event')
        previous = event['at']
    scheduled = []
    for order, wake in enumerate(config['wakes']):
        if 'cron' in wake:
            inputs = ((at, 'cron') for at in
                      range((start // HOUR + 1) * HOUR, end + 1, HOUR))
        else:
            inputs = ((event['at'], f'event:{i}') for i, event in enumerate(trace['events'])
                      if event['source'] == wake['source'] and event['event'] == wake['event'])
        for at, cause in inputs:
            scheduled.append((at, order, wake['target'], wake['event'], cause))
    return [(at, target, event, cause) for at, _, target, event, cause in sorted(scheduled, key=lambda row: row[:2])]


def load():
    return json.loads((HERE / 'manifest.json').read_text())


class WakeReplayTests(unittest.TestCase):
    def test_schema_and_frozen_replay(self):
        config = load()
        self.assertEqual(replay(config, TRACE), EXPECTED)
        self.assertEqual(replay(config, copy.deepcopy(TRACE)), EXPECTED)
        reordered = json.loads(json.dumps(config, sort_keys=True))
        self.assertEqual(replay(reordered, TRACE), EXPECTED)

    def test_hour_boundary_is_not_redelivered(self):
        trace = {'start': HOUR, 'end': 2 * HOUR, 'events': []}
        self.assertEqual(replay(load(), trace), [(2 * HOUR, 'narrator', 'test.echo', 'cron')])
        self.assertEqual(replay(load(), {'start': HOUR, 'end': HOUR, 'events': []}), [])

    def test_unmatched_and_wrong_source_do_not_wake(self):
        trace = {'start': 0, 'end': 3, 'events': [
            {'at': 1, 'source': WORLD, 'event': 'speech.end'},
            {'at': 2, 'source': SOURCE, 'event': 'unknown.event'}]}
        self.assertEqual(replay(load(), trace), [])

    def test_declarations_drive_replay(self):
        config = load()
        config['wakes'] = config['wakes'][:-1]
        self.assertEqual(replay(config, TRACE), [r for r in EXPECTED if r[3] != 'cron'])
        config = load()
        config['wakes'][0]['source'] = WORLD
        self.assertEqual(replay(config, TRACE), [r for r in EXPECTED if r[1] != 'speaker'])

    def test_invalid_compositions(self):
        mutations = [
            lambda c: c.update(extra=True),
            lambda c: c['coglets']['policy']['manifest'].update(wakes=[]),
            lambda c: c['coglets']['policy']['manifest']['budgets'].update(memory_pages=0),
            lambda c: c['coglets']['narrator']['manifest'].update(id=c['coglets']['builder']['manifest']['id']),
            lambda c: c['coglets']['builder'].update(guest='../../outside'),
            lambda c: c['coglets']['speaker'].update(grants=[]),
            lambda c: c['coglets']['speaker']['grants'].append('unneeded.operation'),
            lambda c: c['wakes'][0].update(target='absent'),
            lambda c: c['wakes'][0].update(event='unsubscribed.event'),
            lambda c: c['wakes'][0].update(source='surface:' + '0' * 64),
            lambda c: c['wakes'][-1].update(cron='* * * * *'),
            lambda c: c['wakes'].append(copy.deepcopy(c['wakes'][0])),
        ]
        for i, mutate in enumerate(mutations):
            with self.subTest(mutation=i):
                config = load()
                mutate(config)
                with self.assertRaises((ValueError, __import__('jsonschema').ValidationError)):
                    validate(config)

    def test_same_time_events_keep_numeric_recording_order(self):
        trace = {'start': 0, 'end': 1, 'events': [
            {'at': 1, 'source': SOURCE, 'event': 'speech.end'} for _ in range(12)]}
        self.assertEqual(replay(load(), trace), [
            (1, 'speaker', 'speech.end', f'event:{i}') for i in range(12)])

    def test_malformed_recording(self):
        for mutate in [lambda t: t.update(start=-1),
                       lambda t: t.update(end=25 * HOUR),
                       lambda t: t['events'][0].update(at=True),
                       lambda t: t['events'][1].update(at=0),
                       lambda t: t['events'][0].update(event='runtime.timer'),
                       lambda t: t['events'][0].update(source='untrusted')]:
            trace = copy.deepcopy(TRACE)
            mutate(trace)
            with self.assertRaises(ValueError):
                replay(load(), trace)


if __name__ == '__main__':
    unittest.main(verbosity=2)

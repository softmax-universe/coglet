"""Offline consumer acceptance, with independent diary digest fixtures."""

import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from tools.offline import narrator_reflect as reflect

ROOT = Path(__file__).resolve().parents[3]


def digest(*parts):
    value = 14695981039346656037
    for part in parts:
        for byte in len(part).to_bytes(8, 'little') + part:
            value ^= byte
            value = (value * 1099511628211) % (2 ** 64)
    return '%016x' % value


def diary(size=3):
    entries = []
    for index in range(size):
        entry = dict(index=index, run_id=f'run-{index}', coglet='speaker',
                     at_ms=index * 10, text=('I noted the user prefers quiet mornings.'
                                            if index == 0 else f'I finished task {index}.'))
        previous = entries[-1]['digest'] if entries else ''
        entry['digest'] = digest(previous.encode(), index.to_bytes(8, 'little'),
                                 entry['run_id'].encode(), b'speaker',
                                 entry['at_ms'].to_bytes(8, 'little'), entry['text'].encode())
        entries.append(entry)
    return entries


def pin(entries, first=0, count=1):
    selected = entries[first:first + count]
    plain = ''.join(f"- [#{e['index']} t={e['at_ms']}] {e['text']}\n" for e in selected)
    return dict(first=first, count=count, head_digest=selected[-1]['digest'],
                text_digest=digest(plain.encode()))


def recorded(entries):
    return dict(version=1, scope='private-cogent', reflection_id='recorded-1',
                range=pin(entries), goals=[], lessons=[],
                preferences=[dict(text='Prefer quiet mornings.', source_entry_ids=[0])])


def planning():
    return dict(stable=dict(identity='assistant', instructions='Follow caller instructions.',
                            kit=['read'], reply_schema={'type': 'object'}),
                tail=dict(observations={'transcript': 'I did not change the alarm.'},
                          events=[], goals=['Finish the report'], program=None))


def empty_state():
    return dict(version=1, scope='private-cogent', reflections=[])


class NarratorReflectTests(unittest.TestCase):
    def setUp(self):
        self.entries = diary()
        self.result = recorded(self.entries)
        self.state = empty_state()
        self.planning = planning()

    def consume(self, **changes):
        args = dict(entries=self.entries, result=self.result, state=self.state,
                    planning=self.planning, scope='private-cogent', first=0, count=1)
        args.update(changes)
        return reflect.consume(**args)

    def test_recorded_reflection_enters_exact_planning_input(self):
        output = self.consume()
        StablePrompt, PromptTail = reflect._planning_types()
        observations = dict(caller=self.planning['tail']['observations'], narrator=dict(
            scope='private-cogent', notice=reflect.NOTICE, recent=self.entries,
            reflections=[self.result]))
        expected = StablePrompt(**self.planning['stable']).build(PromptTail(
            observations=observations, events=[], goals=['Finish the report'], program=None))
        self.assertEqual(output['planning_input'], expected)
        self.assertEqual(set(expected), {'system', 'user'})
        self.assertEqual(json.loads(expected['system']), self.planning['stable'])
        self.assertNotIn('Prefer quiet mornings.', expected['system'])
        self.assertEqual(output['state']['reflections'], [self.result])

    def test_reflection_is_bound_to_frozen_diary_range(self):
        for key, value in [('head_digest', '0' * 16), ('text_digest', '0' * 16),
                           ('first', 1), ('count', 2), ('first', True), ('count', 0)]:
            with self.subTest(key=key, value=value):
                result = copy.deepcopy(self.result)
                result['range'][key] = value
                with self.assertRaises(reflect.Invalid):
                    self.consume(result=result)
        with self.assertRaises(reflect.Invalid):
            self.consume(first=1)
        changed = copy.deepcopy(self.entries)
        changed[0]['text'] = 'Different diary content'
        with self.assertRaises(reflect.Invalid):
            self.consume(entries=changed)

    def test_later_diary_growth_does_not_change_reflection(self):
        first = self.consume(recent_count=0)
        later = self.consume(entries=diary(60), state=first['state'], recent_count=0)
        self.assertEqual(first, later)
        recent = self.consume(entries=diary(60), state=first['state'])
        narrator = json.loads(recent['planning_input']['user'])['observations']['narrator']
        self.assertEqual(narrator['recent'][0]['index'], 10)
        self.assertNotIn('quiet mornings', json.dumps(narrator['recent']))
        self.assertEqual(narrator['reflections'], [self.result])
        self.assertIn('Prefer quiet mornings.', recent['planning_input']['user'])

    def test_duplicate_result_is_idempotent(self):
        first = self.consume()
        replay = self.consume(state=first['state'])
        self.assertEqual(first, replay)
        # JSON key ordering is not a different recorded result.
        result = dict(reversed(list(self.result.items())))
        self.assertEqual(first, self.consume(state=first['state'], result=result))

    def test_conflicting_identity_or_unknown_source_entry_is_rejected(self):
        state = self.consume()['state']
        conflict = copy.deepcopy(self.result)
        conflict['preferences'][0]['text'] = 'Prefer loud mornings.'
        with self.assertRaises(reflect.Invalid):
            self.consume(state=state, result=conflict)
        for source in (1, 4096, -1, True, '0'):
            result = copy.deepcopy(self.result)
            result['preferences'][0]['source_entry_ids'] = [source]
            with self.subTest(source=source), self.assertRaises(reflect.Invalid):
                self.consume(result=result)
        duplicate = copy.deepcopy(state)
        duplicate['reflections'].append(copy.deepcopy(self.result))
        with self.assertRaises(reflect.Invalid):
            self.consume(state=duplicate)

    def files(self, directory, entries=None, result=None, state=None):
        data = dict(diary=''.join(json.dumps(e, separators=(',', ':')) + '\n'
                                  for e in (self.entries if entries is None else entries)),
                    result=json.dumps(self.result if result is None else result),
                    state=json.dumps(self.state if state is None else state),
                    planning=json.dumps(self.planning))
        paths = {}
        for key, value in data.items():
            path = Path(directory) / (key + '.json')
            path.write_text(value)
            paths[key] = path
        return paths

    def cli(self, paths, *extra):
        command = [sys.executable, '-B', '-m', 'tools.offline', 'narrator-reflect']
        for key, path in paths.items():
            command += ['--' + key, str(path)]
        return subprocess.run(command + ['--scope', 'private-cogent', '--first', '0',
                                        '--count', '1'] + list(extra), cwd=ROOT,
                              capture_output=True, timeout=10)

    def test_reflection_cli_leaves_all_inputs_unchanged(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.files(directory)
            before = {p: (p.read_bytes(), p.stat().st_mtime_ns) for p in paths.values()}
            output = self.cli(paths)
            self.assertEqual(output.returncode, 0, output.stderr)
            self.assertEqual(output.stderr, b'')
            self.assertEqual(json.loads(output.stdout), self.consume())
            self.assertEqual(before, {p: (p.read_bytes(), p.stat().st_mtime_ns)
                                      for p in paths.values()})
            self.assertEqual(set(Path(directory).iterdir()), set(paths.values()))
        inputs = [self.entries, self.result, self.state, self.planning]
        before = copy.deepcopy(inputs)
        output = self.consume()
        self.assertEqual(before, inputs)
        output['state']['reflections'][0]['preferences'][0]['text'] = 'changed output'
        self.assertEqual(before, inputs)

    def test_invalid_result_emits_no_state_or_prompt(self):
        with tempfile.TemporaryDirectory() as directory:
            result = copy.deepcopy(self.result)
            result['preferences'][0]['source_entry_ids'] = [999]
            paths = self.files(directory, result=result)
            before = {p: p.read_bytes() for p in paths.values()}
            output = self.cli(paths)
            self.assertEqual(output.returncode, 2)
            self.assertEqual(output.stdout, b'')
            self.assertEqual(output.stderr, b'narrator-reflect: invalid or over-budget input\n')
            self.assertEqual(before, {p: p.read_bytes() for p in paths.values()})

    def test_subprocess_durable_preference_beyond_recent_window(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.files(directory)
            first = self.cli(paths)
            self.assertEqual(first.returncode, 0, first.stderr)
            state = json.loads(first.stdout)['state']
            durable = Path(directory) / 'durable-state.json'
            durable.write_text(json.dumps(state))
            # Resume from durable caller-owned state and an appended snapshot.
            paths['state'] = durable
            paths['diary'].write_text(''.join(json.dumps(e) + '\n' for e in diary(80)))
            resumed = self.cli(paths)
            self.assertEqual(resumed.returncode, 0, resumed.stderr)
            output = json.loads(resumed.stdout)
            self.assertEqual(output['state'], state)
            narrator = json.loads(output['planning_input']['user'])['observations']['narrator']
            self.assertEqual([e['index'] for e in narrator['recent']], list(range(30, 80)))
            self.assertNotIn('quiet mornings', json.dumps(narrator['recent']))
            self.assertEqual(narrator['reflections'][0]['preferences'][0],
                             dict(text='Prefer quiet mornings.', source_entry_ids=[0]))

    def test_bounds_scope_and_prior_state_are_revalidated(self):
        mutations = [lambda r: r.update(scope='other'),
                     lambda r: r.update(version=True),
                     lambda r: r.update(extra='not accepted'),
                     lambda r: r.update(goals=[{'text': 'x', 'source_entry_ids': [0]}] * 17),
                     lambda r: r['preferences'][0].update(text='é' * 257),
                     lambda r: r['preferences'][0].update(source_entry_ids=[]),
                     lambda r: r['preferences'][0].update(source_entry_ids=[0, 0])]
        for mutate in mutations:
            result = copy.deepcopy(self.result)
            mutate(result)
            with self.subTest(result=result), self.assertRaises(reflect.Invalid):
                self.consume(result=result)
            state = empty_state()
            state['reflections'] = [result]
            with self.assertRaises(reflect.Invalid):
                self.consume(state=state)
        for count in (-1, 51, True):
            with self.assertRaises(reflect.Invalid):
                self.consume(recent_count=count)
        result = copy.deepcopy(self.result)
        result['reflection_id'] = 'new-record'
        state = self.consume()['state']
        state['reflections'][0]['range']['text_digest'] = 'bad'
        with self.assertRaises(reflect.Invalid):
            self.consume(result=result, state=state)
        with patch.object(reflect, 'MAX_REFLECTIONS', 1):
            with self.assertRaises(reflect.Invalid):
                self.consume(result=result, state=self.consume()['state'])

    def test_cli_argument_errors_do_not_echo_private_values(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.files(directory)
            for extra in (('--unknown-private-option', 'secret-value'),
                          ('--count', 'secret-value'), ('--recent-count', '-1')):
                output = self.cli(paths, *extra)
                self.assertEqual(output.returncode, 2)
                self.assertEqual(output.stdout, b'')
                self.assertNotIn(b'secret-value', output.stderr)
                self.assertNotIn(b'unknown-private', output.stderr)

    def test_no_network_or_subprocess_and_output_budget_is_atomic(self):
        with patch('socket.socket', side_effect=AssertionError('network used')), \
                patch('subprocess.Popen', side_effect=AssertionError('process used')):
            self.consume()
        for name in ('MAX_JSON_BYTES', 'MAX_OUTPUT_BYTES'):
            with patch.object(reflect, name, 1), self.assertRaises(reflect.Invalid):
                self.consume()

    def test_strict_json_read_limits_and_nonregular_inputs(self):
        with tempfile.TemporaryDirectory() as directory:
            paths = self.files(directory)
            for raw in (b'{"version":1,"version":1}', b'NaN', b'{"x":1.0}',
                        b'"\\ud800"', b'[' * 1100):
                paths['result'].write_bytes(raw)
                output = self.cli(paths)
                self.assertEqual(output.returncode, 2)
                self.assertEqual(output.stdout, b'')
                self.assertNotIn(str(paths['result']).encode(), output.stderr)
            if hasattr(os, 'mkfifo'):
                fifo = Path(directory) / 'fifo'
                os.mkfifo(fifo)
                paths['result'] = fifo
                self.assertEqual(self.cli(paths).returncode, 2)


if __name__ == '__main__':
    unittest.main()

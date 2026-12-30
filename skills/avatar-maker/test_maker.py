"""End-to-end local authoring and model-tool boundary tests; no services."""
import io
import json
import tempfile
import unittest
from pathlib import Path

from maker import TOOLS, Maker, call, serve
from validate import Invalid, validate


class AuthoringTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.store = Path(self.tmp.name) / 'private'
        self.m = Maker(self.store, 'owner-a')

    def tearDown(self):
        self.m.close()
        self.tmp.cleanup()

    def test_conversation_select_export_undo_restart(self):
        choices = call(self.m, 'avatar_make', {'brief': 'make main #123456'})
        self.assertEqual(len(choices), 3)
        self.assertEqual(len({p['choice']['avatar'] for p in choices}), 3)
        self.assertIsNone(self.m.current()['selected'])
        token = choices[1]['candidate']
        edited = call(self.m, 'avatar_edit', {'candidate': token, 'brief': 'wear pocket'})
        edited = call(self.m, 'avatar_edit', {'candidate': edited['candidate'], 'brief': 'nod gently'})
        self.assertEqual(edited['choice']['outfit'], 'pocket')
        self.assertEqual(edited['behavior']['keys']['h_pitch'][1], [0.5, 4])
        self.assertEqual(edited['swatches']['main'], '#123456')
        self.assertIsNone(self.m.current()['selected'])
        first = self.m.select(token, 0)
        self.assertEqual(first['selected'], choices[1])
        self.m.select(edited['candidate'], 1)
        pack = self.m.selected_pack(Path(self.tmp.name) / 'export')
        self.assertEqual(validate(Path(self.tmp.name) / 'export'), pack)
        self.assertEqual(pack['choice'], edited['choice'])
        with self.assertRaises(FileExistsError):
            self.m.selected_pack(Path(self.tmp.name) / 'export')
        restored = self.m.undo(2)
        self.assertEqual(restored['selected'], choices[1])
        with self.assertRaises(Invalid):
            self.m.select(token, 1)
        with self.assertRaises(Invalid):
            self.m.undo(1)
        other = Maker(self.store, 'owner-a')
        try:
            self.assertEqual(other.current(), restored)
        finally:
            other.close()

    def test_owner_isolation_and_tool_authority(self):
        token = self.m.make()[0]['candidate']
        other = Maker(self.store, 'owner-b')
        try:
            for operation in (lambda: other.preview(token), lambda: other.revise(token, brief='stay still'),
                              lambda: other.select(token, 0)):
                with self.assertRaises(Invalid):
                    operation()
            self.assertEqual(other.current(), {'revision': 0, 'selected': None})
            self.m.select(token, 0)
            own = other.make()[0]['candidate']
            other.select(own, 0)
            other.undo(1)
            self.assertEqual(self.m.current()['selected']['candidate'], token)
        finally:
            other.close()
        self.assertEqual({t['name'] for t in TOOLS},
                         {'avatar_make', 'avatar_edit', 'avatar_preview', 'avatar_current'})
        for name, args in [('avatar_select', {'candidate': token}), ('avatar_undo', {}),
                           ('avatar_make', {'owner': 'owner-b'}), ('avatar_preview', {'candidate': token, 'path': '/tmp/no'})]:
            with self.assertRaises(Invalid):
                call(self.m, name, args)

    def test_structured_edits_preserve_other_parts(self):
        token = self.m.make()[0]['candidate']
        before = self.m._get(token)
        changes = {'colors': {'id': 'warm', 'roles': {'main': '#654321'}},
                   'choice': {'colors': 'warm'}}
        result = self.m.revise(token, changes=changes)
        after = self.m._get(result['candidate'])
        for key in ('avatars', 'styles', 'behaviors', 'outfits'):
            self.assertEqual(before[key], after[key])
        changes['colors']['roles']['main'] = '#000000'
        result['swatches']['main'] = '#ffffff'
        self.assertEqual(self.m.preview(result['candidate'])['swatches']['main'], '#654321')
        original_outfit = before['outfits'][0]
        original_outfit['fits']['biscuit']['scale'] = [0.9, 0.9, 0.9]
        self.m.revise(token, changes={'outfit': original_outfit})
        self.m.revise(token, changes={'style': {'id': 'soft', 'kind': 'plush'}, 'choice': {'style': 'soft'}})

    def test_malformed_never_commits(self):
        token = self.m.make()[0]['candidate']
        self.m.select(token, 0)
        before = self.m.current()
        count = self.m.db.execute('SELECT count(*) FROM draft').fetchone()[0]
        for changes in [None, [], {}, {'code': 'run()'}, {'choice': {'avatar': '../elsewhere'}},
                        {'colors': {'id': 'bad', 'roles': {'main': 'https://example.org'}}},
                        {'behavior': {'id': 'bad', 'length': 2, 'loop': True,
                                      'keys': {'exec': [[0, 1]]}}},
                        {'outfit': {'id': 'bad'}}, {'style': {'id': 'bad', 'kind': 'shader'}}]:
            with self.subTest(changes=changes), self.assertRaises((Invalid, TypeError, KeyError)):
                call(self.m, 'avatar_edit', {'candidate': token, 'changes': changes})
        with self.assertRaises(Invalid):
            self.m.revise(token, brief='make me a dragon from a URL')
        with self.assertRaises(Invalid):
            self.m.revise(token, brief='stay still', changes={})
        self.assertEqual(self.m.current(), before)
        self.assertEqual(self.m.db.execute('SELECT count(*) FROM draft').fetchone()[0], count)

    def test_quota_and_stale_cross_connection(self):
        token = self.m.make()[0]['candidate']
        other = Maker(self.store, 'owner-a')
        try:
            self.m.select(token, 0)
            with self.assertRaises(Invalid):
                other.select(token, 0)
        finally:
            other.close()
        for _ in range(7):
            self.m.make()
        with self.assertRaises(Invalid):
            self.m.make()
        with self.assertRaises(Invalid):
            self.m.revise(token, brief='stay still')
        self.assertEqual(self.m.db.execute('SELECT count(*) FROM draft').fetchone()[0], 24)

    def test_cli_person_controls_and_stdio(self):
        import subprocess
        import sys
        command = [sys.executable, '-B', str(Path(__file__).with_name('maker.py')),
                   '--store', str(self.store), '--owner', 'owner-a']
        token = self.m.make()[0]['candidate']
        selected = subprocess.run(command + ['--select', token, '--expected-revision', '0'],
                                  capture_output=True, text=True, check=True)
        self.assertEqual(json.loads(selected.stdout)['selected']['candidate'], token)
        subprocess.run(command + ['--export', str(Path(self.tmp.name) / 'cli-pack')],
                       capture_output=True, text=True, check=True)
        validate(Path(self.tmp.name) / 'cli-pack')
        subprocess.run(command + ['--undo', '--expected-revision', '1'],
                       capture_output=True, text=True, check=True)
        self.assertIsNone(self.m.current()['selected'])
        response = subprocess.run(command, input='{"jsonrpc":"2.0","id":1,"method":"tools/list"}\n',
                                  capture_output=True, text=True, check=True)
        self.assertEqual(json.loads(response.stdout)['result']['tools'], TOOLS)
        refused = subprocess.run(command + ['--select', token], capture_output=True, text=True, check=False)
        self.assertNotEqual(refused.returncode, 0)

    def test_private_store_refusals(self):
        public = Path(self.tmp.name) / 'public'
        public.mkdir(mode=0o755)
        with self.assertRaises(Invalid):
            Maker(public, 'owner-a')
        link = Path(self.tmp.name) / 'link'
        link.symlink_to(self.store)
        with self.assertRaises(Invalid):
            Maker(link, 'owner-a')

    def test_mcp_end_to_end_and_host_selection(self):
        def rpc(method, params=None):
            incoming = io.StringIO(json.dumps({'jsonrpc': '2.0', 'id': 7, 'method': method,
                                               'params': params or {}}) + '\n')
            outgoing = io.StringIO()
            serve(self.m, incoming, outgoing)
            return json.loads(outgoing.getvalue())['result']
        self.assertIn('tools', rpc('initialize')['capabilities'])
        self.assertEqual(rpc('tools/list')['tools'], TOOLS)
        result = rpc('tools/call', {'name': 'avatar_make', 'arguments': {'brief': 'nod gently'}})
        candidates = json.loads(result['content'][0]['text'])
        result = rpc('tools/call', {'name': 'avatar_edit', 'arguments': {
            'candidate': candidates[0]['candidate'], 'brief': 'make main #abcdef'}})
        edited = json.loads(result['content'][0]['text'])
        self.assertIsNone(self.m.current()['selected'])
        self.m.select(edited['candidate'], 0)  # separate person-facing host control
        selected = rpc('tools/call', {'name': 'avatar_current', 'arguments': {}})
        self.assertEqual(json.loads(selected['content'][0]['text'])['selected'], edited)
        result = rpc('tools/call', {'name': 'avatar_select', 'arguments': {'candidate': edited['candidate']}})
        self.assertTrue(result['isError'])
        for text in ['[]', '{', '{"jsonrpc":"2.0","method":"ping","id":1,"id":2}',
                     '{"jsonrpc":"2.0","method":"tools/call","id":1,"params":null}']:
            output = io.StringIO()
            serve(self.m, io.StringIO(text + '\n'), output)
            self.assertIn('error', json.loads(output.getvalue()))
        output = io.StringIO()
        serve(self.m, io.StringIO('x' * ((1 << 20) + 1) + '\n'), output)
        self.assertEqual(output.getvalue(), '')


if __name__ == '__main__':
    unittest.main()

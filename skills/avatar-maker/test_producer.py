import io
import json
import tempfile
import unittest

from maker import serve
from producer import Producer


class ProducerTests(unittest.TestCase):
    def test_registry_request_revision_and_isolation(self):
        with tempfile.TemporaryDirectory() as directory:
            with Producer(directory, 'owner', 'cogent', 'chat') as producer:
                registry = {}

                def register(schema, handler):
                    registry[schema['name']] = handler
                    return lambda: registry.pop(schema['name'])

                remove = producer.register(register)
                self.assertEqual(set(registry), {'avatar_make', 'avatar_edit',
                                                'avatar_preview', 'avatar_current'})
                made = registry['avatar_make']({'brief': 'make main #123456'})
                self.assertEqual(len(made['candidates']), 3)
                token = made['candidates'][0]['candidate']
                edited = registry['avatar_edit']({'candidate': token, 'brief': 'change main #abcdef'})
                self.assertNotEqual(made['candidates'][0], edited['candidates'][0])
                self.assertEqual(edited['current'], {'revision': 0, 'selected': None})
                for binding in [('other', 'cogent', 'chat'), ('owner', 'other', 'chat'),
                                ('owner', 'cogent', 'other')]:
                    with Producer(directory, *binding) as other:
                        with self.assertRaises(ValueError):
                            other.request('avatar_preview', {'candidate': token})
                for name in ['avatar_select', 'avatar_undo', 'export']:
                    with self.assertRaises(ValueError):
                        producer.request(name, {})
                with self.assertRaises(ValueError):
                    producer.request('avatar_make', {'owner': 'other'})
                remove()
                self.assertFalse(registry)
            with self.assertRaises(ValueError):
                producer.request('avatar_current', {})
            with Producer(directory, 'owner', 'cogent', 'chat') as reopened:
                self.assertEqual(reopened.request('avatar_preview', {'candidate': token})['candidates'][0],
                                 made['candidates'][0])

    def test_stdio_uses_conversation_not_raw_maker(self):
        with tempfile.TemporaryDirectory() as directory:
            with Producer(directory, 'owner', 'cogent', 'chat') as producer:
                incoming = io.StringIO(json.dumps({'jsonrpc': '2.0', 'id': 1,
                    'method': 'tools/call', 'params': {'name': 'avatar_make', 'arguments': {}}}) + '\n')
                outgoing = io.StringIO()
                serve(None, incoming, outgoing, dispatch=producer.request)
                answer = json.loads(json.loads(outgoing.getvalue())['result']['content'][0]['text'])
                self.assertEqual(len(answer['candidates']), 3)
                self.assertIn('visual', answer['candidates'][0])
                self.assertEqual(answer['current']['revision'], 0)


if __name__ == '__main__':
    unittest.main()

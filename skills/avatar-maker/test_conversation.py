"""Owner isolation and host/model separation for private conversation responses."""
import tempfile
import unittest

from conversation import Conversation
from maker import Maker
from validate import Invalid


class ConversationTests(unittest.TestCase):
    def test_revision_selection_undo_and_owner_isolation(self):
        with tempfile.TemporaryDirectory() as directory:
            a, b = Maker(directory, 'owner-a'), Maker(directory, 'owner-b')
            try:
                chat, other = Conversation(a), Conversation(b)
                response = chat.request('avatar_make', {'brief': 'make main #123456'})
                self.assertEqual(response['current'], {'revision': 0, 'selected': None})
                self.assertEqual(len(response['candidates']), 3)
                first = response['candidates'][0]
                self.assertEqual(first['visual']['palette']['main'], '#123456')
                revised = chat.request('avatar_edit', {'candidate': first['candidate'], 'brief': 'change main #abcdef'})['candidates'][0]
                self.assertNotEqual(revised['candidate'], first['candidate'])
                self.assertEqual(chat.state()['revision'], 0)
                for method in ('avatar_preview', 'avatar_edit'):
                    args = {'candidate': first['candidate']}
                    if method == 'avatar_edit':
                        args['brief'] = 'wear none'
                    with self.assertRaises(Invalid):
                        other.request(method, args)
                with self.assertRaises(Invalid):
                    other.select(first['candidate'], 0)
                for method in ('avatar_select', 'avatar_undo', 'select', 'undo'):
                    with self.assertRaises(Invalid):
                        chat.request(method, {})
                with self.assertRaises(Invalid):
                    chat.request('avatar_make', {'brief': 'make main #123456', 'owner': 'owner-b'})
                chosen = chat.select(revised['candidate'], 0)
                self.assertEqual(chosen['selected']['candidate'], revised['candidate'])
                self.assertEqual(chosen['selected']['visual']['palette']['main'], '#abcdef')
                with self.assertRaises(Invalid):
                    chat.select(first['candidate'], 0)
                self.assertEqual(chat.undo(1), {'revision': 2, 'selected': None})
                self.assertEqual(other.state(), {'revision': 0, 'selected': None})
            finally:
                a.close()
                b.close()

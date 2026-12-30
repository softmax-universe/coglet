"""Supervisor-bound private conversation producer; no HTTP or person ingress."""
import argparse
import hashlib
import json
import sys
from pathlib import Path

from conversation import Conversation
from maker import Maker, serve
from validate import need


class Producer:
    """One trusted binding, one SQLite connection, one serialized dispatcher.

    Construct on the owning thread after authenticating the session and checking
    Cogent ownership. Binding values are supervisor facts, never tool arguments.
    The digest is a storage namespace, not authentication or a bearer credential.
    """

    def __init__(self, private_store, owner, cogent, conversation):
        for value in (owner, cogent):
            need(isinstance(value, str) and 1 <= len(value) <= 256, 'binding required')
        need(isinstance(conversation, str) and 1 <= len(conversation) <= 64 and
             all(c.isascii() and (c.isalnum() or c == '-') for c in conversation),
             'conversation binding required')
        scope = json.dumps([owner, cogent, conversation], separators=(',', ':')).encode()
        self._maker = Maker(private_store, hashlib.sha256(scope).hexdigest())
        self._conversation = Conversation(self._maker)
        self._closed = False

    @property
    def tools(self):
        return self._conversation.tools

    def register(self, register_tool):
        """Register only existing model tools on an already authorized dispatcher.

        register_tool(schema, handler) must return an unregister callback. The
        host owns private delivery of handler results and removes registrations
        before close; registering here does not grant a tool to any Cogent.
        """
        removers = []
        try:
            for tool in self.tools:
                name = tool['name']
                removers.append(register_tool(tool, lambda arguments, name=name:
                                              self.request(name, arguments)))
        except Exception:
            for remove in reversed(removers):
                remove()
            raise
        return lambda: [remove() for remove in reversed(removers)]

    def request(self, name, arguments):
        need(not self._closed, 'producer closed')
        return self._conversation.request(name, arguments)

    def close(self):
        if not self._closed:
            self._closed = True
            self._maker.close()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--store', required=True, type=Path)
    parser.add_argument('--owner', required=True)
    parser.add_argument('--cogent', required=True)
    parser.add_argument('--conversation', required=True)
    args = parser.parse_args()
    with Producer(args.store, args.owner, args.cogent, args.conversation) as producer:
        serve(None, sys.stdin, sys.stdout, dispatch=producer.request)


if __name__ == '__main__':
    main()

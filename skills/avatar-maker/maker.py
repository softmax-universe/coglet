"""Owner-bound, local avatar authoring. Pack data never supplies code or paths."""
import copy
import json
import os
import re
import secrets
import sqlite3
import stat
import tempfile
from pathlib import Path

from make_example import ASSETS, example
from validate import MAX_JSON, Invalid, json_data, need, obj, validate

ASSET_NAMES = {'biscuit': '01-biscuit', 'pebble': '04-pebble', 'bramble': '07-bramble'}


def checked(manifest):
    """Validate a private snapshot with only trusted, fixed bundled geometry."""
    raw = json.dumps(manifest, allow_nan=False).encode()
    manifest = json_data(raw)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for avatar in manifest['avatars']:
            need(avatar['id'] in ASSET_NAMES, 'unsupported geometry')
            name = ASSET_NAMES[avatar['id']]
            (root / (avatar['id'] + '.bear')).write_bytes((ASSETS / (name + '.bear')).read_bytes())
        (root / 'pack.json').write_bytes(raw)
        return validate(root)


def seed():
    with tempfile.TemporaryDirectory() as tmp:
        return example(Path(tmp) / 'pack')


def edit(manifest, changes):
    """Closed data edit: replace one catalog entry, or update choice, never files."""
    obj(changes, [], ['choice', 'colors', 'behavior', 'outfit', 'style'])
    need(bool(changes), 'empty edit')
    result = copy.deepcopy(manifest)
    for part, catalog in [('colors', 'colors'), ('behavior', 'behaviors'),
                          ('outfit', 'outfits'), ('style', 'styles')]:
        if part not in changes:
            continue
        entry = changes[part]
        need(isinstance(entry, dict) and isinstance(entry.get('id'), str), 'part object')
        result[catalog] = [e for e in result[catalog] if e['id'] != entry['id']] + [entry]
    if 'choice' in changes:
        need(isinstance(changes['choice'], dict), 'choice object')
        need(changes['choice'].keys() <= result['choice'].keys(), 'unknown choice')
        result['choice'].update(changes['choice'])
    return checked(result)


def conversation(manifest, text):
    """Small honest deterministic grammar; unsupported prose is not guessed."""
    need(isinstance(text, str) and len(text) <= 256, 'brief length')
    text = text.strip().lower()
    match = re.fullmatch(r'(?:make|change) (\w+) (#[0-9a-f]{6})', text)
    if match:
        roles = next((c['roles'] for c in manifest['colors'] if c['id'] == manifest['choice']['colors']), {})
        return edit(manifest, {'colors': {'id': 'custom', 'roles': dict(roles, **{match[1]: match[2]})},
                               'choice': {'colors': 'custom'}})
    match = re.fullmatch(r'(?:wear|use outfit) (none|neckerchief|pocket)', text)
    if match:
        return edit(manifest, {'choice': {'outfit': match[1]}})
    match = re.fullmatch(r'use (biscuit|pebble|bramble)', text)
    if match:
        return edit(manifest, {'choice': {'avatar': match[1]}})
    if text in ('nod gently', 'nod more', 'stay still'):
        if text == 'stay still':
            return edit(manifest, {'choice': {'behavior': 'idle'}})
        angle = 4 if text == 'nod gently' else 12
        return edit(manifest, {'behavior': {'id': 'custom-nod', 'length': 2, 'loop': False,
                                           'keys': {'h_pitch': [[0, 0], [0.5, angle], [1, -2], [2, 0]]}},
                               'choice': {'behavior': 'custom-nod'}})
    raise Invalid('unsupported brief; use structured changes or documented phrases')


class Maker:
    """Trusted host binds an authenticated owner once, never from tool arguments.

    A store directory is provisioned by the host, not an upload or a shared
    workspace. Separate bound instances may share it; every lookup is scoped.
    Selection/undo are host-only methods, deliberately absent from model tools.
    """

    def __init__(self, directory, owner):
        need(isinstance(owner, str) and 1 <= len(owner) <= 128, 'owner binding')
        directory = Path(directory)
        directory.mkdir(mode=0o700, parents=False, exist_ok=True)
        st = directory.lstat()
        need(stat.S_ISDIR(st.st_mode) and st.st_uid == os.getuid() and
             stat.S_IMODE(st.st_mode) == 0o700, 'private store required')
        db = directory / 'authoring.sqlite'
        if db.exists() or db.is_symlink():
            st = db.lstat()
            need(stat.S_ISREG(st.st_mode) and st.st_uid == os.getuid() and
                 stat.S_IMODE(st.st_mode) == 0o600, 'private database required')
        else:
            fd = os.open(db, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
            os.close(fd)
        self.db = sqlite3.connect(db)
        self.owner = owner
        self.db.executescript('''
            CREATE TABLE IF NOT EXISTS draft(owner TEXT, id TEXT, body TEXT,
                PRIMARY KEY(owner,id));
            CREATE TABLE IF NOT EXISTS selection(owner TEXT, sequence INTEGER,
                draft TEXT, PRIMARY KEY(owner,sequence));
        ''')

    def close(self):
        self.db.close()

    def _get(self, candidate):
        need(isinstance(candidate, str), 'candidate required')
        row = self.db.execute('SELECT body FROM draft WHERE owner=? AND id=?',
                              (self.owner, candidate)).fetchone()
        need(row is not None, 'candidate unavailable')
        return json.loads(row[0])

    def _save(self, manifest):
        manifest = checked(manifest)
        token = secrets.token_hex(16)
        with self.db:
            self.db.execute('BEGIN IMMEDIATE')
            count = self.db.execute('SELECT count(*) FROM draft WHERE owner=?', (self.owner,)).fetchone()[0]
            need(count < 24, 'private draft quota reached')
            self.db.execute('INSERT INTO draft VALUES (?,?,?)', (self.owner, token, json.dumps(manifest)))
        return self.preview(token)

    def make(self, brief='make main #557e90'):
        """Three private alternatives, no change to selection."""
        base = conversation(seed(), brief)
        # Reserve all three slots atomically; failed requests retain no partial set.
        self.db.execute('BEGIN IMMEDIATE')
        try:
            count = self.db.execute('SELECT count(*) FROM draft WHERE owner=?', (self.owner,)).fetchone()[0]
            need(count <= 21, 'private draft quota reached')
            results = []
            for avatar in ASSET_NAMES:
                m = edit(base, {'choice': {'avatar': avatar}})
                token = secrets.token_hex(16)
                self.db.execute('INSERT INTO draft VALUES (?,?,?)', (self.owner, token, json.dumps(m)))
                results.append(self.preview(token))
            self.db.commit()
            return results
        except Exception:
            self.db.rollback()
            raise

    def revise(self, candidate, brief=None, changes=None):
        need((brief is None) != (changes is None), 'supply brief or changes, not both')
        m = self._get(candidate)
        return self._save(conversation(m, brief) if brief is not None else edit(m, changes))

    def preview(self, candidate):
        m = self._get(candidate)
        choice = m['choice']
        palette = next((c['roles'] for c in m['colors'] if c['id'] == choice['colors']), {})
        # No HTML, URLs, filesystem paths, owner identity or executable preview.
        # This data sampler is deliberately not a native render qualification.
        return {'candidate': candidate, 'choice': choice, 'swatches': palette,
                'behavior': next((b for b in m['behaviors'] if b['id'] == choice['behavior']), None),
                'outfit': next((o for o in m['outfits'] if o['id'] == choice['outfit']), None),
                'proof': 'validated data sampler; not native rendering', 'service_cost_usd': 0}

    def current(self):
        row = self.db.execute('SELECT sequence,draft FROM selection WHERE owner=? ORDER BY sequence DESC LIMIT 1',
                              (self.owner,)).fetchone()
        return {'revision': row[0] if row else 0,
                'selected': self.preview(row[1]) if row and row[1] else None}

    def select(self, candidate, expected_revision):
        """Host invokes ONLY after the person explicitly chooses this exact token.

        expected_revision prevents stale conversations from replacing a newer
        choice. This commits an authoring choice, not a native renderer install.
        """
        self.db.execute('BEGIN IMMEDIATE')
        try:
            self._get(candidate)
            return self._commit_selection(candidate, expected_revision)
        except Exception:
            self.db.rollback()
            raise

    def _commit_selection(self, candidate, expected_revision):
        current = self.current()['revision']
        need(type(expected_revision) is int and current == expected_revision, 'stale selection')
        need(current < 128, 'selection quota reached')
        self.db.execute('INSERT INTO selection VALUES (?,?,?)', (self.owner, current + 1, candidate))
        self.db.commit()
        return self.current()

    def undo(self, expected_revision):
        """Host-only explicit undo; append a revision, never erase history."""
        self.db.execute('BEGIN IMMEDIATE')
        try:
            current = self.current()['revision']
            need(current > 0, 'nothing to undo')
            row = self.db.execute('SELECT draft FROM selection WHERE owner=? AND sequence=?',
                                  (self.owner, current - 1)).fetchone()
            return self._commit_selection(row[0] if row else None, expected_revision)
        except Exception:
            self.db.rollback()
            raise

    def selected_pack(self, destination):
        """Trusted host materializes a NEW private directory; never a model tool."""
        selected = self.current()['selected']
        need(selected is not None, 'nothing selected')
        m = checked(self._get(selected['candidate']))
        destination = Path(destination)
        destination.mkdir(mode=0o700, exist_ok=False)
        for a in m['avatars']:
            source = ASSETS / (ASSET_NAMES[a['id']] + '.bear')
            (destination / a['file']).write_bytes(source.read_bytes())
        (destination / 'pack.json').write_text(json.dumps(m))
        validate(destination)
        return m


TOOLS = [
    {'name': 'avatar_make', 'description': 'Make three private avatar alternatives; never applies them.',
     'inputSchema': {'type': 'object', 'properties': {'brief': {'type': 'string'}}, 'additionalProperties': False}},
    {'name': 'avatar_edit', 'description': 'Revise a private candidate using a brief OR closed pack-part changes.',
     'inputSchema': {'type': 'object', 'properties': {'candidate': {'type': 'string'}, 'brief': {'type': 'string'},
                                                  'changes': {'type': 'object'}},
                     'required': ['candidate'], 'additionalProperties': False}},
    {'name': 'avatar_preview', 'description': 'Private swatches, outfit mesh and behavior keys, not a native render.',
     'inputSchema': {'type': 'object', 'properties': {'candidate': {'type': 'string'}},
                     'required': ['candidate'], 'additionalProperties': False}},
    {'name': 'avatar_current', 'description': 'Read the explicitly selected authoring choice.',
     'inputSchema': {'type': 'object', 'properties': {}, 'additionalProperties': False}},
]


def call(maker, name, arguments):
    """Model-facing allowlist. No identity, paths, selection or arbitrary code."""
    obj(arguments, [], {'avatar_make': ['brief'], 'avatar_edit': ['candidate', 'brief', 'changes'],
                        'avatar_preview': ['candidate'], 'avatar_current': []}.get(name, []))
    handlers = {'avatar_make': maker.make, 'avatar_edit': maker.revise,
                'avatar_preview': maker.preview, 'avatar_current': maker.current}
    need(name in handlers, 'unknown tool')
    try:
        return handlers[name](**arguments)
    except (TypeError, KeyError, IndexError, OverflowError) as e:
        raise Invalid('malformed arguments') from e


def serve(maker, incoming, outgoing, *, dispatch=None):
    """MCP stdio JSON-RPC; supervisor owns process lifetime and owner binding."""
    if dispatch is None:
        dispatch = lambda name, arguments: call(maker, name, arguments)
    while True:
        line = incoming.readline(MAX_JSON + 2)
        if not line:
            return
        if len(line.encode()) > MAX_JSON:
            return  # fail closed, never parse a truncated frame as another request
        request_id = None
        try:
            request = json_data(line.encode())
            obj(request, ['jsonrpc', 'method'], ['id', 'params'])
            request_id = request.get('id')
            need(request['jsonrpc'] == '2.0', 'JSON-RPC version')
            method = request['method']
            if method == 'notifications/initialized':
                continue
            need(type(request_id) in (str, int), 'request id')
            if method == 'initialize':
                result = {'protocolVersion': '2024-11-05', 'capabilities': {'tools': {}},
                          'serverInfo': {'name': 'avatar-maker', 'version': '1.0'}}
            elif method == 'ping':
                result = {}
            elif method == 'tools/list':
                result = {'tools': TOOLS}
            elif method == 'tools/call':
                params = obj(request.get('params'), ['name', 'arguments'])
                try:
                    data = call(maker, params['name'], params['arguments'])
                    result = {'content': [{'type': 'text', 'text': json.dumps(data)}]}
                except (ValueError, TypeError, OSError, sqlite3.Error):
                    result = {'isError': True, 'content': [{'type': 'text', 'text': 'Avatar request refused; check arguments and private quotas.'}]}
            else:
                raise Invalid('unknown method')
            reply = {'jsonrpc': '2.0', 'id': request_id, 'result': result}
        except (ValueError, TypeError, KeyError, RecursionError):
            reply = {'jsonrpc': '2.0', 'id': request_id, 'error': {'code': -32600, 'message': 'Invalid avatar request'}}
        outgoing.write(json.dumps(reply) + '\n')
        outgoing.flush()


if __name__ == '__main__':
    import argparse
    import sys
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--store', required=True, type=Path, help='host-provisioned private store')
    parser.add_argument('--owner', required=True, help='host-authenticated opaque owner binding')
    actions = parser.add_mutually_exclusive_group()
    actions.add_argument('--select', metavar='CANDIDATE', help='person-facing explicit selection, never a model tool')
    actions.add_argument('--undo', action='store_true', help='person-facing explicit undo')
    actions.add_argument('--export', type=Path, help='materialize selected pack in a new private directory')
    parser.add_argument('--expected-revision', type=int, help='revision shown to the person before selection/undo')
    args = parser.parse_args()
    if (args.select or args.undo) and args.expected_revision is None:
        parser.error('selection/undo requires --expected-revision')
    instance = Maker(args.store, args.owner)
    try:
        if args.select:
            print(json.dumps(instance.select(args.select, args.expected_revision)))
        elif args.undo:
            print(json.dumps(instance.undo(args.expected_revision)))
        elif args.export:
            instance.selected_pack(args.export)
            print('Exported validated selected data; not installed in a renderer.')
        else:
            serve(instance, sys.stdin, sys.stdout)
    finally:
        instance.close()

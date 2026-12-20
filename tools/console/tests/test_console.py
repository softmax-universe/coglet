import copy
import json
import sys
import subprocess
import tempfile
import threading
import unittest
from pathlib import Path
from urllib.request import Request, urlopen
from urllib.error import HTTPError

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from schema import parse, validate
from server import BASE, make_server, loopback_authority
import argparse


def demo():
    return json.loads((BASE / 'fixtures/demo.json').read_text())


class SchemaTests(unittest.TestCase):
    def test_valid_unique_per_device_identity_and_logical_ownership(self):
        d=validate(demo())
        self.assertNotEqual(next(n for n in d['nodes'] if n['id']=='mac.voice')['id'], 'phone.voice')
        self.assertIn('hub.builder',next(n for n in d['nodes'] if n['id']=='hub.runtime')['children'])
        self.assertIn('hub.builder',next(n for n in d['nodes'] if n['id']=='factory')['children'])

    def test_invalid_refs_duplicate_ids_containment_types_and_cycles(self):
        mutations=[lambda d:d['nodes'][0]['children'].append('missing'),
                   lambda d:d['nodes'].append(copy.deepcopy(d['nodes'][0])),
                   lambda d:d['edges'][0].update(target='missing'),
                   lambda d:next(n for n in d['nodes'] if n['id']=='factory')['children'].append('cogent'),
                   lambda d:d['nodes'][0]['children'].append('mac.voice'),
                   lambda d:next(n for n in d['nodes'] if n['id']=='mac.runtime')['children'].append('hub.builder')]
        for mutation in mutations:
            with self.subTest(mutation=mutation):
                d=demo();mutation(d)
                with self.assertRaises(ValueError):validate(d)

    def test_finite_bounded_coordinates_text_size_version_and_depth(self):
        for value in [float('nan'),float('inf'),100001,True,'3',10**2000]:
            d=demo();d['nodes'][0]['position']['x']=value
            with self.subTest(value=value), self.assertRaises(ValueError):validate(d)
        for change in [lambda d:d.update(schemaVersion=2),lambda d:d['nodes'][0].update(label='x'*4097),lambda d:d['layout']['regions'][0].update(x=100001),lambda d:d['layout']['regions'][0].update(parent='view-world')]:
            d=demo();change(d)
            with self.assertRaises(ValueError):validate(d)
        with self.assertRaises(ValueError):parse(b' '*1000001)
        with self.assertRaises(ValueError):parse(b'{"schemaVersion":1,"schemaVersion":1}')

    def test_presence_set_attention_exclusion_limit_and_unknown(self):
        for change in [lambda p:p['present'].append(p['attention']),lambda p:p.update(limit=1),lambda p:p['present'].append('mac'),lambda p:p.update(attention='missing'),lambda p:p['present'].append('mac.voice')]:
            d=demo();change(d['presence'])
            with self.assertRaises(ValueError):validate(d)
        d=demo();d['presence']={'known':False,'attention':None,'present':[],'limit':4};validate(d)

    def test_malformed_reference_types_are_validation_errors(self):
        for change in [lambda d:d.update(root=[]), lambda d:d['presence'].update(attention={}),lambda d:d['edges'][0].update(source=[]),lambda d:d['layout']['regions'][0].update(node={}),lambda d:d['nodes'][0].update(kind=[]),lambda d:d['nodes'][1].update(preview={'caption':[]}),lambda d:d['nodes'][0].update(description={}),lambda d:d['presence'].pop('attention')]:
            d=demo();change(d)
            with self.assertRaises(ValueError):validate(d)


def _corpus_find(doc, kind, id_):
    items = doc['nodes'] if kind == 'node' else doc['edges'] if kind == 'edge' else doc['layout']['regions']
    return next(x for x in items if x['id'] == id_)


def _corpus_key(seg):
    return seg['$repeat'][0] * seg['$repeat'][1] if isinstance(seg, dict) else seg


def _corpus_at(doc, path):
    cur = doc
    for seg in path:
        seg = _corpus_key(seg)
        kind, _, id_ = seg.partition(':') if isinstance(seg, str) else ('', '', '')
        if id_ and kind in ('node', 'edge', 'region'):
            cur = _corpus_find(doc, kind, id_)
        else:
            cur = cur[seg]
    return cur


def _corpus_value(doc, value):
    if not isinstance(value, dict):
        return value
    if '$repeat' in value:
        item, n = value['$repeat']
        return item * n if isinstance(item, str) else [item] * n
    if '$clone' in value:
        return copy.deepcopy(_corpus_at(doc, value['$clone']))
    if '$nest' in value:
        v = 0
        for _ in range(value['$nest']):
            v = {'n': v}
        return v
    if '$regions' in value:
        return [{'id': f'r{i}', 'node': 'world', 'x': 0, 'y': 0} for i in range(value['$regions'])]
    return value


def corpus_apply(doc, ops):
    for o in ops:
        parent = _corpus_at(doc, o['path'][:-1])
        last = _corpus_key(o['path'][-1])
        if o['op'] == 'set':
            parent[last] = _corpus_value(doc, o['value'])
        elif o['op'] == 'append':
            parent[last].append(_corpus_value(doc, o['value']))
        elif o['op'] == 'delete':
            del parent[last]
        else:
            raise AssertionError(o['op'])
    return doc


class CorpusParityTests(unittest.TestCase):
    """Shared corpus also driven against model.js by tests/model.test.mjs."""
    corpus = json.loads((Path(__file__).resolve().parent / 'invalid_corpus.json').read_text())

    def test_valid_documents_accepted(self):
        for c in self.corpus['valid']:
            with self.subTest(case=c['name']):
                validate(corpus_apply(demo(), c['ops']))

    def test_invalid_documents_rejected(self):
        self.assertGreater(len(self.corpus['invalid']), 50)
        for c in self.corpus['invalid']:
            with self.subTest(case=c['name']):
                doc = corpus_apply(demo(), c['ops'])
                with self.assertRaises(ValueError):
                    validate(copy.deepcopy(doc))
                with self.assertRaises(ValueError):
                    parse(json.dumps(doc).encode())

    def test_raw_invalid_inputs_rejected(self):
        for c in self.corpus['raw_invalid']:
            with self.subTest(case=c['name']):
                raw = b' ' * c['pad'] if 'pad' in c else c['text'].encode()
                with self.assertRaises(ValueError):
                    parse(raw)


def nested(depth):
    """A value whose own nesting adds `depth` container levels."""
    value = 0
    for _ in range(depth):
        value = [value]
    return value


class SchemaBoundaryTests(unittest.TestCase):
    def assertRefused(self, d, message):
        with self.assertRaises(ValueError) as c:
            validate(d)
        self.assertIn(message, str(c.exception))

    def extra_node(self, id_, kind='coglet'):
        # Unowned filler node; only used for kinds without a physical-owner rule.
        return {'id': id_, 'kind': kind, 'label': id_, 'children': [], 'position': {'x': 0, 'y': 0}}

    def test_parse_refuses_duplicate_keys_at_any_level(self):
        for raw in [b'{"schemaVersion":1,"schemaVersion":1}',
                    b'{"a":{"b":1,"b":2}}',
                    b'{"a":[{"b":1,"b":1}]}']:
            with self.subTest(raw=raw), self.assertRaises(ValueError) as c:
                parse(raw)
            self.assertEqual(str(c.exception), 'duplicate JSON key')
        text = json.dumps(demo())
        dup = text[:-1] + ',"title":"again"}'
        with self.assertRaises(ValueError) as c:
            parse(dup.encode())
        self.assertEqual(str(c.exception), 'duplicate JSON key')

    def test_parse_max_bytes_exact_and_over_limit(self):
        compact = json.dumps(demo(), separators=(',', ':')).encode()
        self.assertLess(len(compact), 1_000_000)
        exact = compact + b' ' * (1_000_000 - len(compact))
        self.assertEqual(len(exact), 1_000_000)
        self.assertEqual(parse(exact)['root'], 'world')
        over = exact + b' '
        self.assertEqual(len(over), 1_000_001)
        with self.assertRaises(ValueError) as c:
            parse(over)
        self.assertEqual(str(c.exception), 'file exceeds 1,000,000 bytes')

    def test_depth_limit_24_ok_25_refused(self):
        # d['extra'] sits at depth 1; nested(n) puts its innermost scalar at depth n + 1.
        d = demo()
        d['extra'] = nested(23)
        validate(d)
        d = demo()
        d['extra'] = nested(24)
        self.assertRefused(d, 'document too deep')

    def test_collection_size_limit_4000_ok_4001_refused(self):
        d = demo()
        d['extra'] = [0] * 4000
        validate(d)
        d['extra'] = [0] * 4001
        self.assertRefused(d, 'collection too large')
        d = demo()
        d['extra'] = {str(i): 0 for i in range(4000)}
        validate(d)
        d['extra'] = {str(i): 0 for i in range(4001)}
        self.assertRefused(d, 'collection too large')

    def test_string_length_limit_4096_ok_4097_refused(self):
        d = demo()
        d['nodes'][0]['label'] = 'x' * 4096
        validate(d)
        d['nodes'][0]['label'] = 'x' * 4097
        self.assertRefused(d, 'text exceeds 4096 characters')
        d = demo()
        d['extra'] = ['y' * 4097]
        self.assertRefused(d, 'text exceeds 4096 characters')

    def test_key_length_limit_128_ok_129_refused(self):
        d = demo()
        d['extra'] = {'k' * 128: 1}
        validate(d)
        d['extra'] = {'k' * 129: 1}
        self.assertRefused(d, 'key too long')
        d = demo()
        d['nodes'][0]['state'] = {'k' * 129: 1}
        self.assertRefused(d, 'key too long')

    def test_node_cap_500_ok_501_refused(self):
        d = demo()
        # Assemblies need a parent, so hang filler assemblies off the world.
        world = d['nodes'][0]
        count = 500 - len(d['nodes'])
        for i in range(count):
            d['nodes'].append(self.extra_node(f'fill{i}', 'assembly'))
            world['children'].append(f'fill{i}')
        self.assertEqual(len(d['nodes']), 500)
        validate(d)
        d['nodes'].append(self.extra_node('fill-over', 'assembly'))
        world['children'].append('fill-over')
        self.assertEqual(len(d['nodes']), 501)
        self.assertRefused(d, 'nodes: expected 1–500 entries')
        d = demo()
        d['nodes'] = []
        self.assertRefused(d, 'nodes: expected 1–500 entries')

    def test_edge_cap_1500_ok_1501_refused(self):
        d = demo()
        template = d['edges'][0]
        d['edges'] = [dict(template, id=f'edge{i}') for i in range(1500)]
        validate(d)
        d['edges'].append(dict(template, id='edge-over'))
        self.assertEqual(len(d['edges']), 1501)
        self.assertRefused(d, 'edges: expected 0–1500 entries')
        d = demo()
        d['edges'] = []
        validate(d)

    def test_region_cap_100_ok_101_refused(self):
        d = demo()
        regions = [{'id': f'r{i}', 'node': 'world', 'x': 0, 'y': 0} for i in range(100)]
        d['layout']['regions'] = regions
        validate(d)
        regions.append({'id': 'r-over', 'node': 'world', 'x': 0, 'y': 0})
        self.assertRefused(d, 'layout.regions required, max 100')

    def test_bool_is_not_accepted_where_int_or_number_required(self):
        for change in [lambda d: d.update(schemaVersion=True),
                       lambda d: d['presence'].update(limit=True),
                       lambda d: d['nodes'][0]['position'].update(x=True),
                       lambda d: d['nodes'][0]['position'].update(y=False),
                       lambda d: d['layout']['regions'][0].update(x=True),
                       lambda d: d['presence'].update(known=1)]:
            d = demo()
            change(d)
            with self.subTest(change=change), self.assertRaises(ValueError):
                validate(d)
        # Floats are numbers for coordinates but not for schemaVersion/limit.
        d = demo()
        d['nodes'][0]['position']['x'] = 1.5
        validate(d)
        for change in [lambda d: d.update(schemaVersion=1.0),
                       lambda d: d['presence'].update(limit=4.0)]:
            d = demo()
            change(d)
            with self.subTest(change=change), self.assertRaises(ValueError):
                validate(d)

    def test_region_parent_missing_and_cycles(self):
        d = demo()
        d['layout']['regions'][1]['parent'] = 'nope'
        self.assertRefused(d, 'region parent missing')
        d = demo()
        d['layout']['regions'][0]['parent'] = 'view-world'
        self.assertRefused(d, 'region parent cycle')
        d = demo()
        d['layout']['regions'][0]['parent'] = 'view-factory'
        self.assertRefused(d, 'region parent cycle')
        d = demo()
        d['layout']['regions'][0]['parent'] = None
        validate(d)

    def test_assembly_without_parent_refused(self):
        d = demo()
        d['nodes'].append(self.extra_node('orphan', 'assembly'))
        self.assertRefused(d, 'assembly needs a parent')
        d['nodes'][0]['children'].append('orphan')
        validate(d)


class ServerTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory(prefix='console-')
        self.source=Path(self.temp.name)/'arbitrary-name.json';self.source.write_text(json.dumps(demo()))
        self.server=make_server(self.source,0);self.thread=threading.Thread(target=self.server.serve_forever);self.thread.start()
        self.url=f'http://127.0.0.1:{self.server.server_port}'

    def tearDown(self):
        self.server.shutdown();self.server.server_close();self.thread.join();self.temp.cleanup()

    def get(self,path):
        with urlopen(self.url+path) as r:return r.read()

    def test_reload_changed_source_and_custom_topology_without_code_changes(self):
        self.assertEqual(json.loads(self.get('/topology'))['title'],'Baby Bear / household')
        d=demo();d['title']='Changed from file';d['nodes'][1]['label']='A new device';self.source.write_text(json.dumps(d))
        response=json.loads(self.get('/topology'));self.assertEqual(response['title'],'Changed from file');self.assertEqual(response['nodes'][1]['label'],'A new device')
        self.source.write_text('{}')
        with self.assertRaises(HTTPError) as c:self.get('/topology')
        self.assertEqual(c.exception.code,422);c.exception.close()

    def test_source_response_preserves_valid_compact_unicode_bytes(self):
        d=demo();d['padding']=['字'*4000 for _ in range(80)]
        raw=json.dumps(d,separators=(',',':'),ensure_ascii=False).encode()
        parse(raw)
        self.assertLessEqual(len(raw),1_000_000)
        self.assertGreater(len(json.dumps(d).encode()),1_000_000)
        self.source.write_bytes(raw)
        self.assertEqual(self.get('/topology'),raw)

    def test_real_cli_entry_custom_descriptor(self):
        process=subprocess.Popen([sys.executable,str(BASE/'server.py'),'--port','0','--topology',str(self.source),'--allow-host','127.0.0.1:62259'],stdout=subprocess.PIPE,text=True)
        try:
            assert process.stdout is not None
            line=process.stdout.readline().strip()
            url=line.split(' ')[1]
            with urlopen(Request(url+'/topology',headers={'Host':'127.0.0.1:62259'})) as response:
                self.assertEqual(json.loads(response.read())['root'],'world')
        finally:
            process.terminate();process.wait(timeout=10)
            if process.stdout is not None:process.stdout.close()

    def test_explicit_alias_only_and_strict_authority_validation(self):
        for authority in ['127.0.0.1:62259','127.1.2.3:1','[::1]:65535']:
            self.assertEqual(loopback_authority(authority),authority)
        for authority in ['*','localhost:62259','evil.example:62259','0.0.0.0:62259','192.168.1.1:80','127.0.0.1','127.0.0.1:0','127.0.0.1:65536','127.0.0.1:062259','127.0.0.01:80','127.0.0.1:80/path','http://127.0.0.1:80','user@127.0.0.1:80','127.0.0.1:80\n','[::]:80']:
            with self.subTest(authority=authority),self.assertRaises(argparse.ArgumentTypeError):loopback_authority(authority)
        alias='127.0.0.1:62259'
        with self.assertRaises(HTTPError) as c:urlopen(Request(self.url+'/topology',headers={'Host':alias}))
        self.assertEqual(c.exception.code,403);c.exception.close()
        server=make_server(self.source,0,[alias]);thread=threading.Thread(target=server.serve_forever);thread.start()
        try:
            url=f'http://127.0.0.1:{server.server_port}'
            for host in [alias,f'127.0.0.1:{server.server_port}',f'localhost:{server.server_port}']:
                with urlopen(Request(url+'/topology',headers={'Host':host})) as response:self.assertEqual(json.loads(response.read())['root'],'world')
            for host in ['127.0.0.1:62258','evil.example','localhost:62259']:
                with self.assertRaises(HTTPError) as c:urlopen(Request(url+'/topology',headers={'Host':host}))
                self.assertEqual(c.exception.code,403);c.exception.close()
        finally:
            server.shutdown();server.server_close();thread.join()

    def test_live_logic_module_is_served_and_imported_by_app(self):
        self.assertEqual(self.get('/live_logic.js'),(BASE/'live_logic.js').read_bytes())
        self.assertIn(b"from './live_logic.js'",self.get('/app.js'))

    def test_exact_allowlist_no_private_reads_host_check_or_upload_writes(self):
        before=self.source.read_bytes()
        for path in ['/schema.py','/fixtures/demo.json','/../schema.py','/%2e%2e/schema.py','/topology?file=/etc/passwd','/etc/passwd']:
            with self.subTest(path=path),self.assertRaises(HTTPError) as c:self.get(path)
            self.assertEqual(c.exception.code,404);c.exception.close()
        for method in ['POST','PUT','DELETE']:
            with self.assertRaises(HTTPError) as c:urlopen(Request(self.url+'/topology',data=b'bad',method=method))
            self.assertEqual(c.exception.code,501);c.exception.close()
        with self.assertRaises(HTTPError) as c:urlopen(Request(self.url+'/topology',headers={'Host':'evil.example'}))
        self.assertEqual(c.exception.code,403);c.exception.close();self.assertEqual(before,self.source.read_bytes())
        self.assertEqual(self.server.server_address[0],'127.0.0.1')
        with urlopen(self.url+'/') as r:
            self.assertIn("default-src 'self'",r.headers['Content-Security-Policy'])


if __name__=='__main__':unittest.main()

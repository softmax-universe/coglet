"""One adapter, artifact-local validation, ordered exact-byte replay identity.

Synthetic pinned artifacts: SDK source proof, not product/native HA acceptance.
"""
from copy import deepcopy
from dataclasses import FrozenInstanceError
import hashlib
import json
import sqlite3

import pytest

from coglet_surface import Operation, ProtocolError, Surface, TrustedExtensionCatalog
from coglet_surface.codec import decode_profile
from test_contract_profile import negotiate, request
from test_surface import SURFACE, COGLET

P01 = 'surface-0.1'
P02 = 'surface-0.2'


def artifact(namespace='babybear', *, entry='home', read='state', action='update', resource='control'):
    base = f'https://example.invalid/{namespace}/{entry}#'
    # Equal local names, including nested refs, deliberately mean DIFFERENT things.
    rules = dict(tag=dict(op='literal', value=namespace),
                 args=dict(op='record', fields=[dict(name='tag', optional=False,
                                                     type=dict(op='ref', name='tag'))]),
                 result=dict(op='ref', name='args'))
    binding = dict(entry=f'{namespace}.{entry}', input=base+'args', output=base+'result',
                   resources=[f'{namespace}.{resource}'], single_owner=True)
    return dict(version=1, namespace=namespace, rules=rules,
                schemas={base+'args': 'args', base+'result': 'result'},
                entries={f'{namespace}.{entry}': [f'{namespace}.{resource}']},
                operations={f'{namespace}.{read}': dict(binding, direction='read'),
                            f'{namespace}.{action}': dict(binding, direction='action')})


def pinned(value=None, selected=P01, *, suffix=b''):
    raw = json.dumps(artifact() if value is None else value).encode() + suffix
    return TrustedExtensionCatalog.from_pinned_bytes(raw, hashlib.sha256(raw).hexdigest(),
                                                     contract_profile=selected)


def pair(selected=P01):
    return [pinned(artifact(ns), selected) for ns in ('babybear', 'feature')]


def compose(units=None):
    return TrustedExtensionCatalog.compose(pair() if units is None else units)


def surface(path, catalog, *, create=True, effects=None, results=None, stop=lambda: None):
    effects = [] if effects is None else effects
    s = Surface(SURFACE, {COGLET}, path, create=create, stop=stop, clock=lambda: 0,
                contract_profile=catalog.contract_profile if catalog else P01, trusted_catalog=catalog)
    for unit in catalog.catalogs if catalog else ():
        for n, b in unit.artifact['operations'].items():
            def execute(args, ctx, n=n):
                effects.append((n, deepcopy(args)))
                return results[n] if results is not None and n in results else dict(tag=n.split('.')[0])
            s.register(Operation(n, b['entry'], b['direction'], b['input'], b['output'],
                                 tuple(b['resources']), lambda a, c: None, execute))
    return s


def ready(s):
    _, caps = negotiate(s, '0.2' if s.contract_profile == P02 else '0.1')
    s.grant([dict(coglet=COGLET, operations=list(s.operations),
                  resources=sorted({r for op in s.operations.values() for r in op.resources}), expires=2_000_000)])
    s.drain()
    return caps[0]['body']['entries']


@pytest.mark.parametrize('selected', [P01, P02])
def test_same_surface_two_namespace_caps_read_action_and_receipt_reopen(tmp_path, selected):
    units = pair(selected)
    c = compose(units)
    effects = []
    path = tmp_path/'shared'
    s = surface(path, c, effects=effects)
    entries = ready(s)
    assert {e['name'] for e in entries} == {'babybear.home', 'feature.home'}
    for ns in ('babybear', 'feature'):
        entry = next(e for e in entries if e['name'] == ns+'.home')
        assert entry['reads'] == [ns+'.state'] and entry['actions'] == [ns+'.update']
        assert entry['exclusive'] == [ns+'.control']
        assert entry['schemas'] == {ns+'.state': f'https://example.invalid/{ns}/home#result',
                                    ns+'.update': f'https://example.invalid/{ns}/home#args'}
        _, replies = request(s, 'read', ns+'.state', dict(tag=ns),
                             cid=('a' if ns == 'babybear' else 'b')*32)
        assert replies[0]['body']['ok'] and replies[0]['body']['value'] == dict(tag=ns)
        raw, replies = request(s, 'act', ns+'.update', dict(tag=ns),
                               cid=('1' if ns == 'babybear' else '2')*32)
        assert replies[0]['body']['accepted']
        assert replies[1]['body']['payload']['status'] == 'succeeded'
        assert replies[1]['body']['payload']['result'] == dict(tag=ns)
    receipt = replies[0]
    saved = dict(s.db.execute('SELECT key,value FROM meta'))
    assert 'catalog_pin' not in saved and 'catalog' not in saved
    assert json.loads(saved['catalog_set']) == dict(version=1, contract_profile=selected,
        catalogs=[dict(raw=u.raw.hex(), sha256=u.sha256) for u in units])
    assert len(effects) == 4
    s.close()
    s = surface(path, compose(pair(selected)), create=False, effects=effects)
    negotiate(s, '0.2' if selected == P02 else '0.1')
    s.receive(raw)  # No new grant: exact original admission/terminal receipt, not another effect.
    replay = [decode_profile(r) for r in s.drain()]
    assert replay[0] == receipt
    assert replay[1]['body']['payload'] == replies[1]['body']['payload']
    assert len(effects) == 4
    s.close()


@pytest.mark.parametrize('ns,other', [('babybear', 'feature'), ('feature', 'babybear')])
def test_cross_artifact_local_rules_never_cross_resolve(tmp_path, ns, other):
    effects = []
    s = surface(tmp_path/'local', compose(), effects=effects)
    ready(s)
    for kind, op in [('read', '.state'), ('act', '.update')]:
        _, replies = request(s, kind, ns+op, dict(tag=other))
        body = replies[0]['body']
        assert body['error']['code'] == 'invalid_argument'
        assert not body.get('accepted', body.get('ok'))
    assert effects == []
    # Correct local arguments must still succeed, not blanket refusal.
    _, replies = request(s, 'read', ns+'.state', dict(tag=ns), cid='3'*32)
    assert replies[0]['body']['value'] == dict(tag=ns)
    assert effects == [(ns+'.state', dict(tag=ns))]
    s.close()


@pytest.mark.parametrize('ns', ['babybear', 'feature'])
def test_output_validation_uses_own_artifact(tmp_path, ns):
    other = 'feature' if ns == 'babybear' else 'babybear'
    results = {ns+'.state': dict(tag=other), ns+'.update': dict(tag=other)}
    s = surface(tmp_path/'outputs', compose(), results=results)
    ready(s)
    _, replies = request(s, 'read', ns+'.state', dict(tag=ns))
    assert not replies[0]['body']['ok'] and replies[0]['body']['error']['code'] == 'internal'
    # Successful provider completion with invalid output cannot become succeeded.
    _, replies = request(s, 'act', ns+'.update', dict(tag=ns), cid='4'*32)
    assert replies[0]['body']['accepted']
    assert replies[1]['body']['payload']['status'] == 'failed'
    s.close()


@pytest.mark.parametrize('bad', [None, [], (), {}, set(), 'catalog', [None], [b'raw'], [object()]])
def test_compose_refuses_invalid_or_empty_inputs(bad):
    with pytest.raises(ValueError):
        TrustedExtensionCatalog.compose(bad)


def test_compose_bounds_singular_identity_and_immutability():
    units = [pinned(artifact('cat'+str(i))) for i in range(17)]
    assert len(compose(units[:16]).catalogs) == 16
    with pytest.raises(ValueError, match='1..16'):
        compose(units)
    c = compose((units[0],))
    assert c.raw is None and c.sha256 is None
    assert c.catalogs[0].raw == units[0].raw and c.catalogs[0].sha256 == units[0].sha256
    assert c.catalogs[0].artifact == units[0].artifact
    with pytest.raises(ValueError, match='no merged artifact'):
        _ = c.artifact
    with pytest.raises(FrozenInstanceError):
        c.contract_profile = P02
    assert compose([c]).ledger_identity() == c.ledger_identity()
    assert compose([compose(units[:8]), compose(units[8:16])]).catalogs == tuple(units[:16])
    with pytest.raises(ValueError, match='1..16'):
        compose([compose(units[:8]), compose(units[8:])])
    # Singular API/raw/pin identity is unchanged.
    u = units[0]
    assert TrustedExtensionCatalog(u.raw, u.sha256) == u
    assert u.catalogs == (u,)
    assert u.ledger_identity() == dict(catalog_pin=u.sha256, catalog=u.raw.hex())


def test_compose_refuses_mixed_profiles():
    with pytest.raises(ValueError, match='profiles differ'):
        compose([pair()[0], pair(P02)[1]])


@pytest.mark.parametrize('field,bad', [('raw', b'{}'), ('sha256', '0'*64)])
def test_corrupt_constituent_refused_before_ledger(tmp_path, field, bad):
    units = pair()
    c = compose(units)
    object.__setattr__(units[1], field, bad)  # Fault injection, not an integration mechanism.
    with pytest.raises(ValueError, match='pin mismatch'):
        compose(units)
    object.__setattr__(c.catalogs[1], field, bad)
    with pytest.raises(ValueError, match='pin mismatch'):
        surface(tmp_path/'never-created', c)
    assert not (tmp_path/'never-created').exists()


@pytest.mark.parametrize('collision', ['entries', 'resources', 'operations', 'schemas'])
def test_rust_collision_contract(collision):
    a = artifact()
    b = artifact('babybear', entry='second', read='get', action='set', resource='second')
    if collision == 'entries':
        b['entries'] = {'babybear.home': ['babybear.second']}
        for binding in b['operations'].values():
            binding['entry'] = 'babybear.home'
    elif collision == 'resources':
        b['entries']['babybear.second'] = ['babybear.control']
        for binding in b['operations'].values():
            binding['resources'] = ['babybear.control']
    elif collision == 'operations':
        b['operations']['babybear.state'] = b['operations'].pop('babybear.get')
    else:
        uri = next(iter(a['schemas']))
        old = next(iter(b['schemas']))
        b['schemas'][uri] = b['schemas'].pop(old)
        for binding in b['operations'].values():
            binding['input'] = uri
    # Both separately valid: fail at composition, not setup parsing.
    units = [pinned(a), pinned(b)]
    with pytest.raises(ValueError, match='duplicate extension catalog '+collision):
        compose(units)


def test_same_namespace_disjoint_units_allowed_but_duplicate_catalog_refused():
    units = [pinned(), pinned(artifact('babybear', entry='second', read='get', action='set', resource='second'))]
    assert len(compose(units).catalogs) == 2
    with pytest.raises(ValueError, match='duplicate'):
        compose([units[0], units[0]])


@pytest.mark.parametrize('namespace', ['speech', 'runtime', 'test', 'other', 'expression', 'llm'])
def test_reserved_namespace_cannot_enter_composition(namespace):
    with pytest.raises(ValueError, match='namespace'):
        pinned(artifact(namespace))


@pytest.mark.parametrize('mutate', [
    lambda a: a['operations'].update({'feature.outside': a['operations'].pop('babybear.state')}),
    lambda a: a['entries'].update({'feature.home': []}),
    lambda a: a['schemas'].update({'https://coglet.dev/spec/messages/common.schema.json#/$defs/event': 'args'}),
    lambda a: a['schemas'].update({'http://example.invalid/args': 'args'}),
    lambda a: a['rules'].update(result=dict(op='ref', name='foreign_only')),
])
def test_namespace_schema_and_rule_scope_protection(mutate):
    a = artifact()
    mutate(a)
    with pytest.raises(ValueError):
        pinned(a)


@pytest.mark.parametrize('change', ['changed', 'reordered', 'dropped', 'absent', 'singular', 'profile'])
def test_ordered_replay_refuses_before_recovery_or_repair(tmp_path, monkeypatch, change):
    path = tmp_path/'identity'
    units = pair()
    s = surface(path, compose(units))
    ready(s)
    request(s, 'act', 'feature.update', dict(tag='feature'))
    s.close()
    with sqlite3.connect(path) as db:
        # A preexisting uncertain action would be repaired if recovery ran.
        db.execute('UPDATE actions SET outcome=NULL')
        db.commit()
        db.execute('PRAGMA journal_mode=DELETE')
        before = db.execute('SELECT * FROM actions').fetchall()
    original = path.read_bytes()
    if change == 'changed':
        units[1] = pinned(artifact('feature'), suffix=b'\n')  # Same semantics, different exact bytes/pin.
        candidate = compose(units)
    elif change == 'reordered':
        candidate = compose(units[::-1])
    elif change == 'dropped':
        candidate = compose(units[:1])
    elif change == 'singular':
        candidate = units[0]
    elif change == 'absent':
        candidate = None
    else:
        candidate = compose(pair(P02))
    recoveries = []
    monkeypatch.setattr(Surface, '_recover', lambda self: recoveries.append(True))
    stops = []
    with pytest.raises(ProtocolError, match='replay identity'):
        surface(path, candidate, create=False, stop=lambda: stops.append(True))
    assert recoveries == []
    assert stops == [True]  # Existing mandatory constructor safety stop is not native work.
    assert path.read_bytes() == original  # No WAL-mode repair or receipt mutation.
    with sqlite3.connect(path) as db:
        assert db.execute('SELECT * FROM actions').fetchall() == before
        assert db.execute('PRAGMA journal_mode').fetchone()[0] == 'delete'


@pytest.mark.parametrize('field', ['raw', 'sha256', 'profile', 'missing_pin'])
def test_retained_constituent_identity_corruption_refused(tmp_path, field):
    path = tmp_path/'corrupt'
    c = compose()
    s = surface(path, c)
    s.close()
    with sqlite3.connect(path) as db:
        manifest = json.loads(db.execute("SELECT value FROM meta WHERE key='catalog_set'").fetchone()[0])
        if field == 'profile':
            manifest['contract_profile'] = P02
        elif field == 'missing_pin':
            del manifest['catalogs'][1]['sha256']
        else:
            manifest['catalogs'][1][field] = '0'*64
        db.execute("UPDATE meta SET value=? WHERE key='catalog_set'", (json.dumps(manifest, sort_keys=True, separators=(',', ':')),))
    with pytest.raises(ProtocolError, match='replay identity'):
        surface(path, c, create=False)


@pytest.mark.parametrize('original', ['singular', 'absent'])
def test_no_silent_migration_of_legacy_identity(tmp_path, original):
    path = tmp_path/'legacy'
    unit = pinned()
    s = surface(path, unit if original == 'singular' else None)
    s.close()
    with pytest.raises(ProtocolError, match='replay identity'):
        surface(path, compose([unit]), create=False)
    s = surface(path, unit if original == 'singular' else None, create=False)
    s.close()

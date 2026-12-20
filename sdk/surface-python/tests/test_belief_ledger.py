"""Timed local ledger acceptance, boundaries and hostile replay (no guest API)."""
import copy
import itertools
import json
from dataclasses import FrozenInstanceError, replace

import pytest

from coglet_surface.belief_ledger import (
    MAX_EDGES, MAX_ID_BYTES, MAX_PAYLOAD_BYTES, MAX_RECORDS, MAX_RESULT_BYTES,
    MAX_RESULTS, MAX_SNAPSHOT_BYTES, Abstention, Batch, BeliefError, BeliefLedger,
    CashOut, Density, Edge, ErrorKind, Observation, Relation, Verification,
)

U64 = (1 << 64) - 1


def claim(id='a', value='kitchen', at=1, **kw):
    return Observation(id, kw.pop('entity', 'device:7'), 'location', value,
                       'sensor:' + id, at, **kw)


def verified(id='a'):
    return claim(id, verified=Verification('location-v1', 'true'))


def result(id='a', value='true'):
    return CashOut(id, 'location-v1', value)


def edge(a='b', b='a', relation=Relation.SUPERSEDES, at=2):
    return Edge(a, b, relation, at)


def add(ledger, observations=(), edges=(), cash_out=()):
    ledger.append(Batch(observations, edges, cash_out))


def refuse(ledger, batch, kind):
    before = (ledger.snapshot(), ledger.observations(), ledger.edges(),
              ledger.resolve('device:7', 'location', U64), ledger.contradiction_density(U64))
    with pytest.raises(BeliefError) as exc:
        ledger.append(batch)
    assert exc.value.kind is kind
    assert before == (ledger.snapshot(), ledger.observations(), ledger.edges(),
                      ledger.resolve('device:7', 'location', U64), ledger.contradiction_density(U64))


def resolution(ledger, at, abstain=None, ids=()):
    r = ledger.resolve('device:7', 'location', at)
    assert r.abstain is abstain
    assert (r.candidates if abstain else tuple(c.id for c in r.observations)) == ids
    return r


def test_preservation_logical_retirement_no_resurrection_and_backdating():
    l = BeliefLedger()
    add(l, [claim('b', 'hall', 20), claim('a', 'kitchen', 10)],
        [edge('a', 'b', Relation.CONFLICTS, 20)])
    resolution(l, 9, Abstention.NO_EVIDENCE)
    resolution(l, 10, ids=('a',))
    resolution(l, 20, Abstention.CONFLICT, ('a', 'b'))
    add(l, edges=[edge(at=30)])
    resolution(l, 29, Abstention.CONFLICT, ('a', 'b'))
    resolution(l, 30, ids=('b',))
    add(l, [claim('c', 'hall', 40)], [edge('c', 'b', Relation.REFUTES, 40)])
    resolution(l, 40, ids=('c',))
    assert l.observations()[1].source == 'sensor:a'
    assert l.observations()[0].observed_at == 20
    assert len(l.observations()) == len(l.edges()) == 3
    add(l, edges=[edge(relation=Relation.REFUTES, at=20)])
    resolution(l, 20, ids=('b',))
    for entity in (None, ''):
        assert l.resolve(entity, 'location', 100).abstain is Abstention.IDENTITY_REQUIRED
    for entity in ('device', 'Device:7', 'device:7 '):
        assert l.resolve(entity, 'location', 100).abstain is Abstention.NO_EVIDENCE


def test_exact_identity_agreement_explicit_conflict_and_owned_values():
    l = BeliefLedger()
    entities = ('é', 'e\u0301', '设备:7')
    add(l, [claim(str(i), e, 0, entity=e) for i, e in enumerate(entities)])
    for e in entities:
        assert l.resolve(e, 'location', 0).observations[0].value == e
    agree = BeliefLedger()
    inputs, results = [verified('b'), verified('a')], [result('a'), result('b')]
    add(agree, inputs, cash_out=results)
    before = agree.snapshot()
    inputs.clear()
    results.clear()
    r = resolution(agree, 1, ids=('a', 'b'))
    with pytest.raises(FrozenInstanceError):
        r.observations[0].value = 'alias'
    with pytest.raises(FrozenInstanceError):
        agree.observations()[0].verified.expected = 'alias'
    assert before == agree.snapshot()
    # Even bypassing frozen-dataclass convenience cannot mutate stored provenance.
    detached = agree.observations()[0]
    object.__setattr__(detached, "value", "alias")
    object.__setattr__(detached.verified, "expected", "alias")
    assert agree.snapshot() == before
    assert agree.observations()[0].value == "kitchen"
    other = copy.copy(agree)
    add(other, edges=[edge(relation=Relation.CONFLICTS)], cash_out=[result('a'), result('b')])
    resolution(agree, 2, ids=('a', 'b'))
    resolution(other, 1, ids=('a', 'b'))
    resolution(other, 2, Abstention.CONFLICT, ('a', 'b'))
    assert other.contradiction_density(2) == Density(2, 2)


@pytest.mark.parametrize('relation', [Relation.SUPERSEDES, Relation.REFUTES])
def test_atomic_cash_out_future_retirement_waiver_and_optional_evidence(relation):
    l = BeliefLedger()
    refuse(l, Batch([verified()]), ErrorKind.CASH_OUT_REQUIRED)
    add(l, [verified()], cash_out=[result()])
    b = Batch([claim('b', 'hall', 2)])
    refuse(l, b, ErrorKind.CASH_OUT_REQUIRED)
    b = replace(b, cash_out=[result(value='false')])
    refuse(l, b, ErrorKind.CASH_OUT_FAILED)
    refuse(l, replace(b, edges=[edge(relation=Relation.CONFLICTS)]), ErrorKind.CASH_OUT_FAILED)
    add(l, b.observations, [edge(relation=relation, at=100)], b.cash_out)
    resolution(l, 2, Abstention.CONFLICT, ('a', 'b'))
    resolution(l, 100, ids=('b',))
    add(l, [claim('c', 'hall', 3)])  # retired in declared history: no further cash-out
    restored = BeliefLedger.reload(l.snapshot())
    assert restored.snapshot() == l.snapshot()
    assert b'"result":"false"' in l.snapshot()
    fresh = BeliefLedger()
    b = Batch([verified(), claim('b', 'hall', 2)], [edge(relation=relation)])
    refuse(fresh, b, ErrorKind.CASH_OUT_REQUIRED)  # new but immediately retired
    refuse(fresh, replace(b, cash_out=[result(value='false')]), ErrorKind.CASH_OUT_FAILED)
    fresh.append(replace(b, cash_out=[result()]))


@pytest.mark.parametrize('results,kind', [
    ([result(), result()], ErrorKind.DUPLICATE),
    ([result('unknown')], ErrorKind.INVALID),
    ([CashOut('a', 'wrong', 'true')], ErrorKind.INVALID),
    ([result(value='')], ErrorKind.INVALID),
    ([result(value='TRUE')], ErrorKind.CASH_OUT_FAILED),
])
def test_cash_out_refusals(results, kind):
    refuse(BeliefLedger(), Batch([verified()], cash_out=results), kind)


def test_graph_refusals_are_atomic():
    l = BeliefLedger()
    add(l, [claim('a', 'x'), claim('b', 'y', 2), claim('c', 'z', 3)])
    refuse(l, Batch([claim('a', 'new', 4)]), ErrorKind.DUPLICATE)
    cases = [
        ([edge('a', 'missing', Relation.CONFLICTS, 3)], ErrorKind.MISSING_ENDPOINT),
        ([edge('a', 'a', Relation.REFUTES, 3)], ErrorKind.INVALID),
        ([edge(at=1)], ErrorKind.INVALID),
        ([edge(relation='unknown')], ErrorKind.INVALID),
        ([edge('a', 'b', Relation.CONFLICTS, 3), edge(relation=Relation.CONFLICTS, at=4)], ErrorKind.DUPLICATE),
        ([edge('a', 'b', at=3), edge('b', 'c', Relation.REFUTES, 3), edge('c', 'a', at=3)], ErrorKind.CYCLE),
    ]
    for edges, kind in cases:
        refuse(l, Batch(edges=edges), kind)
    for field in ('entity', 'predicate'):
        c = replace(claim('d'), **{field: 'other'})
        refuse(l, Batch([c], [edge('d', 'a', at=3)]), ErrorKind.INVALID)
    add(l, edges=[edge(at=3)])
    refuse(l, Batch(edges=[edge(at=4)]), ErrorKind.DUPLICATE)
    refuse(l, Batch(), ErrorKind.INVALID)
    refuse(l, Batch(cash_out=[result()]), ErrorKind.INVALID)
    refuse(l, Batch([claim('d')], cash_out=[result('d')]), ErrorKind.INVALID)


def test_density_distinct_vertices_unrelated_denominator_and_roundtrip():
    l = BeliefLedger()
    assert l.contradiction_density(0) == Density()
    assert l.contradiction_density(0).per_100() == 0
    add(l, [claim('a', 'x'), claim('b', 'y'), claim('c', 'z'),
            claim('d', 'other', 0, entity='unrelated')],
        [edge('a', 'b', Relation.CONFLICTS, 1)])
    assert l.contradiction_density(0) == Density(0, 1)
    assert l.contradiction_density(1) == Density(3, 4)
    assert l.contradiction_density(1).per_100() == 75
    add(l, edges=[edge('c', 'a'), edge('c', 'b', Relation.REFUTES)])
    assert l.contradiction_density(2) == Density(0, 2)
    restored = BeliefLedger.reload(l.snapshot())
    assert restored.snapshot() == l.snapshot()
    for at in (0, 1, 2, U64):
        assert restored.resolve('device:7', 'location', at) == l.resolve('device:7', 'location', at)
        assert restored.contradiction_density(at) == l.contradiction_density(at)


@pytest.mark.parametrize('field,limit', [
    ('id', MAX_ID_BYTES), ('entity', MAX_ID_BYTES), ('predicate', MAX_ID_BYTES),
    ('source', MAX_ID_BYTES), ('value', MAX_PAYLOAD_BYTES),
    ('check', MAX_ID_BYTES), ('expected', MAX_RESULT_BYTES),
])
def test_inclusive_utf8_text_bounds(field, limit):
    def batch(s):
        c = verified()
        if field in ('check', 'expected'):
            c = replace(c, verified=replace(c.verified, **{field: s}))
        else:
            c = replace(c, **{field: s})
        return Batch([c], cash_out=[CashOut(c.id, c.verified.check, c.verified.expected)])
    exact = 'é' * (limit // 2)
    l = BeliefLedger()
    l.append(batch(exact))
    assert BeliefLedger.reload(l.snapshot()).snapshot() == l.snapshot()
    for bad in (exact + 'x', '', '\ud800', b'x', 3, True, None):
        refuse(BeliefLedger(), batch(bad), ErrorKind.INVALID)


@pytest.mark.parametrize('bad', [True, False, -1, U64 + 1, 1.0, '1', None])
def test_time_types_reject_bool_and_non_uint64(bad):
    l = BeliefLedger()
    refuse(l, Batch([claim(at=bad)]), ErrorKind.INVALID)
    add(l, [claim(), claim('b')])
    refuse(l, Batch(edges=[edge(at=bad)]), ErrorKind.INVALID)
    for read in (lambda: l.resolve('device:7', 'location', bad),
                 lambda: l.contradiction_density(bad)):
        with pytest.raises(BeliefError):
            read()
    end = BeliefLedger()
    add(end, [claim(at=U64)])
    resolution(end, U64, ids=('a',))


def test_count_bounds_and_result_history():
    l = BeliefLedger()
    add(l, [claim(str(i)) for i in range(MAX_RECORDS)])
    refuse(l, Batch([claim('overflow')]), ErrorKind.LIMIT)
    edges = [edge(str(i), str(j), Relation.CONFLICTS)
             for i, j in itertools.combinations(range(33), 2)]
    add(l, edges=edges[:MAX_EDGES])
    refuse(l, Batch(edges=edges[MAX_EDGES:MAX_EDGES + 1]), ErrorKind.LIMIT)
    results = [result(str(i)) for i in range(64)]
    history = BeliefLedger()
    add(history, [verified(str(i)) for i in range(64)], cash_out=results)
    for i in range(1, 64):
        add(history, [claim(f'extra:{i}')], cash_out=results)
    assert sum(len(b['cash_out']) for b in json.loads(history.snapshot())['batches']) == MAX_RESULTS
    refuse(history, Batch([claim('overflow')], cash_out=results), ErrorKind.LIMIT)
    assert BeliefLedger.reload(history.snapshot()).snapshot() == history.snapshot()


def test_result_bounds_and_snapshot_escape_size_atomicity(monkeypatch):
    l = BeliefLedger()
    c = replace(verified(), verified=Verification('location-v1', '\0' * MAX_RESULT_BYTES))
    add(l, [c], cash_out=[result(value=c.verified.expected)])
    for bad in ('x' * (MAX_RESULT_BYTES + 1), '\udfff', ''):
        refuse(l, Batch([claim('b')], cash_out=[result(value=bad)]), ErrorKind.INVALID)
    assert BeliefLedger.reload(l.snapshot()).snapshot() == l.snapshot()
    full = Batch([claim(str(i), '\0' * MAX_PAYLOAD_BYTES) for i in range(MAX_RECORDS)])
    refuse(BeliefLedger(), full, ErrorKind.LIMIT)
    plain = Batch([claim(str(i), 'x' * MAX_PAYLOAD_BYTES) for i in range(MAX_RECORDS)])
    refuse(BeliefLedger(), plain, ErrorKind.LIMIT)
    empty = BeliefLedger().snapshot()
    exact = empty + b' ' * (MAX_SNAPSHOT_BYTES - len(empty))
    assert BeliefLedger.reload(exact).snapshot() == empty
    # Must refuse size before JSON decoding, even when bytes are invalid.
    import coglet_surface.belief_ledger as module
    def never_decode(*a, **kw):
        pytest.fail('oversized snapshot decoded')
    monkeypatch.setattr(module.json, 'loads', never_decode)
    with pytest.raises(BeliefError) as exc:
        BeliefLedger.reload(exact + b'\xff')
    assert exc.value.kind is ErrorKind.LIMIT


@pytest.mark.parametrize('bad', [
    b'{}', b'{"version":2,"batches":[]}', b'{"version":true,"batches":[]}',
    b'{"version":1.0,"batches":[]}', b'{"version":1,"batches":[],"extra":0}',
    b'{"version":1,"version":1,"batches":[]}', b'{"Version":1,"batches":[]}',
    b'{"version":1,"batches":null}', b'{"version":1,"batches":[{}]}',
    b'{"version":1,"batches":[]}0', b'\xff', b'[]', b'null', b'NaN',
    b'[' * 2000, b'{"version":1,"batches":[{"observations":null,"edges":[],"cash_out":[]}]}',
])
def test_adversarial_json_envelopes(bad):
    with pytest.raises(BeliefError):
        BeliefLedger.reload(bad)


def test_adversarial_replay_records_and_history():
    l = BeliefLedger()
    add(l, [verified(), claim('b', 'hall', 2)], cash_out=[result()])
    add(l, edges=[edge()], cash_out=[result(value='false')])
    raw = l.snapshot()
    def reject(doc):
        with pytest.raises(BeliefError):
            BeliefLedger.reload(json.dumps(doc, ensure_ascii=True).encode())
    for field in ('id', 'entity', 'predicate', 'value', 'source', 'observed_at', 'verified'):
        doc = json.loads(raw)
        del doc['batches'][0]['observations'][0][field]
        reject(doc)
    for field in ('from', 'to', 'relation', 'effective_at'):
        doc = json.loads(raw)
        del doc['batches'][1]['edges'][0][field]
        reject(doc)
    replacements = [
        (b'"source":"sensor:a"', b'"source":"\\ud800"'),
        (b'"source":"sensor:a"', b'"source":"\\udfff"'),
        (b'"source":"sensor:a"', b'"source":"a","source":"b"'),
        (b'"check":"location-v1"', b'"check":"wrong"'),
        (b'"result":"true"', b'"result":"false"'),
        (b'"to":"a"', b'"to":"missing"'),
        (b'"observed_at":1', b'"observed_at":true'),
        (b'"verified":null', b'"verified":{}'),
        (b'"effective_at":2', b'"effective_at":null'),
        (b'"relation":"Supersedes"', b'"relation":"supersedes"'),
        (b'"expected":"true"', b'"expected":"true","extra":0'),
    ]
    for old, new in replacements:
        assert old in raw
        with pytest.raises(BeliefError):
            BeliefLedger.reload(raw.replace(old, new, 1))
    doc = json.loads(raw)
    doc['batches'].reverse()  # no trusted final-state import; replay each transaction
    reject(doc)
    doc = json.loads(raw)
    doc['batches'][1]['edges'].append({'from': 'a', 'to': 'b', 'relation': 'Refutes', 'effective_at': 2})
    reject(doc)
    # Valid surrogate pairs and literal backslashes survive, without normalization.
    u = BeliefLedger()
    add(u, [claim('😀', '\\ud800\0')])
    escaped = json.dumps(json.loads(u.snapshot()), ensure_ascii=True).encode()
    assert BeliefLedger.reload(escaped).snapshot() == u.snapshot()


def test_invalid_python_shapes_and_no_callbacks():
    l = BeliefLedger()
    for b in (None, {}, Batch('abc'), Batch([{}]), Batch([], [None]), Batch([], [], [None])):
        refuse(l, b, ErrorKind.INVALID)
    c = replace(claim(), verified=lambda: pytest.fail('callback invoked'))
    refuse(l, Batch([c]), ErrorKind.INVALID)
    with pytest.raises(BeliefError):
        l.resolve(True, 'location', 0)
    with pytest.raises(BeliefError):
        BeliefLedger.reload('not bytes')

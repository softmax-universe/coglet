"""Caller-owned presentation only: no provider, transport, or grant changes."""
from copy import deepcopy
from dataclasses import replace
import hashlib
import json

import pytest

from coglet_surface.tool_deferral import (
    Entry, GrantedCatalog, History, Identity, Invocation, Limits, Request, Tool,
    expand, project,
)


def tool(name, raw=None, eligible=True):
    raw = raw if raw is not None else b'{ "type" : "object", "description": "pinned" }\n'
    return Tool(name, raw, hashlib.sha256(raw).hexdigest(), eligible)


def fixture():
    catalog = GrantedCatalog.from_tools('granted/one', 7, [
        tool('used'), tool('requested'), tool('unused'), tool('always', eligible=False)])
    history = History(catalog.identity, 0, 10, True, (Invocation('used', 3),))
    request = Request(catalog.identity, ('requested',))
    return catalog, history, request


def run(catalog, history, request, **kwargs):
    return project(catalog, history, request, logical_time=10,
                   previous_logical_time=9, **kwargs)


def test_complete_unused_history_defers_and_used_or_requested_stays_full():
    c, h, r = fixture()
    result = run(c, h, r)
    assert result.entries == (Entry('used', c.tools[0].schema),
        Entry('requested', c.tools[1].schema), Entry('unused', None),
        Entry('always', c.tools[3].schema))
    assert json.loads(result.encoded)[2] == {'name': 'unused'}
    assert run(c, h, r) == result
    # Multiple invocations of one tool are usage, not duplicate catalog IDs.
    assert run(c, replace(h, invocations=(Invocation('used', 0), Invocation('used', 10))), r) == result
    zero = run(c, replace(h, invocations=()), Request(c.identity))
    assert [e.schema is None for e in zero.entries] == [True, True, True, False]


def test_incomplete_history_never_implies_unused():
    c, h, r = fixture()
    for events in ((), h.invocations):
        result = run(c, replace(h, complete=False, invocations=events), r)
        assert all(e.schema is not None for e in result.entries)
        assert result.omitted_encoded_bytes == 0
    for invalid in (None, replace(h, through=9), replace(h, complete=1)):
        with pytest.raises(ValueError):
            run(c, invalid, r)


def test_expand_returns_exact_pinned_schema_bytes():
    raw = ' {"z":"雪", "a":1} \n'.encode()
    c = GrantedCatalog.from_tools('pin', 1, [tool('b', raw), tool('a', b' { } ')])
    result = expand(c, Request(c.identity, ('a', 'b')))
    assert result.entries == (Entry('b', raw), Entry('a', b' { } '))
    assert result.entries[0].schema is raw
    assert result.schema_bytes == len(raw) + 5
    assert expand(c, Request(c.identity)).entries == ()
    corrupted = replace(c, tools=(replace(c.tools[0], schema=b'{}'), c.tools[1]))
    with pytest.raises(ValueError):
        expand(corrupted, Request(c.identity, ('b',)))


def test_unknown_ids_revision_mismatch_and_duplicate_ids_refuse():
    c, h, r = fixture()
    for identity in (replace(c.identity, revision=8), replace(c.identity, catalog_id='other'),
                     replace(c.identity, sha256='0' * 64)):
        with pytest.raises(ValueError):
            run(c, replace(h, identity=identity), r)
        with pytest.raises(ValueError):
            run(c, h, replace(r, identity=identity))
        with pytest.raises(ValueError):
            expand(c, replace(r, identity=identity))
    for ids in (('missing',), ('used', 'used')):
        with pytest.raises(ValueError):
            run(c, h, Request(c.identity, ids))
        with pytest.raises(ValueError):
            expand(c, Request(c.identity, ids))
    with pytest.raises(ValueError):
        run(c, replace(h, invocations=(Invocation('missing', 1),)), r)
    with pytest.raises(ValueError):
        GrantedCatalog.from_tools('pin', 0, (tool('same'), tool('same')))
    for corrupt in (replace(c, identity=replace(c.identity, sha256='bad')),
                    replace(c, tools=tuple(reversed(c.tools))),
                    replace(c, tools=(replace(c.tools[0], eligible=False),) + c.tools[1:])):
        with pytest.raises(ValueError):
            run(corrupt, h, r)


def test_time_regression_and_exact_over_limits_refuse_atomically():
    c, h, r = fixture()
    before = deepcopy((c, h, r))
    for events in ((Invocation('used', 5), Invocation('unused', 4)),
                   (Invocation('used', 11),), (Invocation('used', -1),)):
        with pytest.raises(ValueError):
            run(c, replace(h, invocations=events), r)
    for now, previous in ((10, 11), (True, None), (2**64, None), (10, -1)):
        with pytest.raises(ValueError):
            project(c, h, r, logical_time=now, previous_logical_time=previous)
    for start, through in ((11, 10), (-1, 10), (0, 11)):
        with pytest.raises(ValueError):
            run(c, replace(h, start=start, through=through), r)

    # Every limit accepts its exact encoded/count boundary and refuses one less.
    # Catalog encoding is a documented deterministic identity frame.
    catalog_frame = json.dumps(dict(catalog_id=c.identity.catalog_id, revision=7,
        tools=[dict(name=t.tool_id, schema=t.schema.decode(), sha256=t.schema_sha256,
                    eligible=t.eligible) for t in c.tools]), ensure_ascii=False,
        separators=(',', ':'), sort_keys=True).encode()
    history_frame = json.dumps(dict(start=0, through=10, complete=True,
        invocations=[dict(name='used', logical_time=3)]),
        separators=(',', ':'), sort_keys=True).encode()
    full = run(c, replace(h, complete=False), r)
    boundaries = dict(max_tools=4, max_invocations=1, max_requested=1,
        max_id_bytes=len(c.identity.catalog_id.encode()),
        max_schema_bytes=len(c.tools[0].schema), max_catalog_bytes=len(catalog_frame),
        max_history_bytes=len(history_frame), max_request_bytes=len(b'["requested"]'),
        max_output_bytes=len(full.encoded))
    for field, exact in boundaries.items():
        assert run(c, h, r, limits=replace(Limits(), **{field: exact}))
        with pytest.raises(ValueError):
            run(c, h, r, limits=replace(Limits(), **{field: exact - 1}))
    for field in Limits.__dataclass_fields__:
        for invalid in (float('inf'), 0, -1, True, 16777217):
            with pytest.raises(ValueError):
                run(c, h, r, limits=replace(Limits(), **{field: invalid}))
    assert (c, h, r) == before
    assert run(c, h, r) == run(*before)


def test_two_step_prompt_catalog_defers_then_expands():
    c, h, _ = fixture()
    first = run(c, h, Request(c.identity))
    prompt_one = b'Choose tool names, then request schemas: ' + first.encoded
    assert {'name': 'unused'} in json.loads(first.encoded)
    request = Request(c.identity, ('unused',))
    expansion = expand(c, request)
    prompt_two = b'Schemas requested in turn one: ' + expansion.encoded
    assert c.tools[2].schema.decode() == json.loads(expansion.encoded)[0]['schema']
    assert prompt_one != prompt_two
    second = project(c, History(c.identity, 0, 11, True, h.invocations), request,
                     logical_time=11, previous_logical_time=first.logical_time)
    assert second.entries[2].schema == c.tools[2].schema
    assert first.entries[2].schema is None
    # Even a previously unknown future request cannot execute anything here.
    assert not hasattr(expansion, 'execute')


def test_accounting_matches_encoded_bytes_and_inputs_are_immutable():
    tools = [tool('雪', b'{"description":"quote \\" and slash \\\\"}'), tool('other')]
    original = deepcopy(tools)
    c = GrantedCatalog.from_tools('unicode', 0, tools)
    events = [Invocation('other', 1)]
    ids = ['雪']
    h = History(c.identity, 0, 10, True, events)
    r = Request(c.identity, ids)
    before = deepcopy((c, h, r))
    result = run(c, h, r)
    full = run(c, replace(h, complete=False), r)
    assert result.projected_encoded_bytes == len(result.encoded)
    assert result.full_encoded_bytes == len(full.encoded)
    assert result.omitted_encoded_bytes == len(full.encoded) - len(result.encoded)
    expanded = expand(c, r)
    assert expanded.encoded_bytes == len(expanded.encoded)
    assert expanded.schema_bytes == len(tools[0].schema)
    assert (c, h, r) == before and tools == original
    tools.clear()
    events.clear()
    ids.clear()
    assert len(c.tools) == 2
    assert result.entries[0].schema == original[0].schema
    assert expanded.entries[0].schema == original[0].schema


@pytest.mark.parametrize('bad', [b'', b'\xff', bytearray(b'{}'), '{}'])
def test_invalid_schema_is_refused(bad):
    with pytest.raises(ValueError):
        GrantedCatalog.from_tools('pin', 0, [Tool('a', bad, '0' * 64)])


@pytest.mark.parametrize('bad', ['', '\ud800', None, 1])
def test_invalid_ids_are_refused(bad):
    with pytest.raises(ValueError):
        GrantedCatalog.from_tools(bad, 0, [])


def test_empty_catalog_and_first_time_are_valid():
    c = GrantedCatalog.from_tools('empty', 0, [])
    result = project(c, History(c.identity, 0, 0, True), Request(c.identity),
                     logical_time=0, previous_logical_time=None)
    assert result.encoded == b'[]'
    assert result.projected_encoded_bytes == result.full_encoded_bytes == 2

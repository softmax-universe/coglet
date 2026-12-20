"""Offline integrated gateway inputs, not provider cache/token claims."""
from copy import deepcopy
from dataclasses import replace
import hashlib
import json

import pytest

from coglet_surface.planning_prompt import PromptTail, StablePrompt
from coglet_surface.projected_planning import assemble
from coglet_surface.tool_deferral import (
    GrantedCatalog, History, Invocation, Limits, Request, Tool,
)


def fixture():
    raw = ' { "z": "雪", "type" : "object" }\n'.encode()
    catalog = GrantedCatalog.from_tools('granted', 7, (
        Tool('used', raw, hashlib.sha256(raw).hexdigest()),
        Tool('unused', b' { } ', hashlib.sha256(b' { } ').hexdigest()),
    ))
    stable = StablePrompt('planner', 'Choose names; ask for needed schemas.',
                          ('observe', 'request_schema'), {'type': 'object'})
    tail = PromptTail({'seen': ['雪']}, [], ['plan'], None)
    history = History(catalog.identity, 0, 10, True, (Invocation('used', 2),))
    return stable, tail, catalog, history, Request(catalog.identity)


def build(*args, **kwargs):
    options = dict(logical_time=10, previous_logical_time=9)
    options.update(kwargs)
    return assemble(*args, **options)


def catalog_text(result):
    return json.loads(result.user)['observations']['tool_catalog']


def test_complete_history_changes_user_catalog_without_changing_system():
    s, t, c, h, r = fixture()
    first = build(s, t, c, h, r)
    second = build(s, replace(t, observations={'seen': ['next']}), c,
                   replace(h, invocations=(Invocation('unused', 3),)), r)
    assert first.system == second.system == s.build(t)['system']
    assert first.user != second.user
    assert json.loads(catalog_text(first)) == [
        {'name': 'used', 'schema': c.tools[0].schema.decode()}, {'name': 'unused'}]
    assert json.loads(catalog_text(second)) == [
        {'name': 'used'}, {'name': 'unused', 'schema': c.tools[1].schema.decode()}]
    assert catalog_text(first).encode() == first.projection.encoded
    user = json.loads(first.user)
    assert user['observations']['observations'] == t.observations
    assert (user['events'], user['goals'], user['program']) == (t.events, t.goals, t.program)
    assert first.projection.omitted_encoded_bytes > 0
    assert build(s, t, c, h, r) == first


def test_incomplete_history_keeps_full_schemas_in_gateway_input():
    s, t, c, h, r = fixture()
    result = build(s, t, c, replace(h, complete=False, invocations=()), r)
    rows = json.loads(catalog_text(result))
    assert [row['schema'].encode() for row in rows] == [tool.schema for tool in c.tools]
    assert result.projection.omitted_encoded_bytes == 0


def test_explicit_expansion_uses_original_pinned_schema_bytes():
    s, t, c, h, r = fixture()
    first = build(s, t, c, h, r)
    assert first.projection.entries[1].schema is None
    # A model's replacement schema can only be ordinary observation text; the
    # explicit request interface accepts pinned identity and names, not schemas.
    model_reply = {'name': 'unused', 'schema': 'replacement model bytes'}
    second = build(s, replace(t, observations=model_reply), c, h,
                   Request(c.identity, ('unused',)))
    assert second.expansion.entries[0].schema is c.tools[1].schema
    assert json.loads(second.expansion.encoded)[0]['schema'].encode() == c.tools[1].schema
    assert json.loads(catalog_text(second))[1]['schema'].encode() == c.tools[1].schema
    assert second.system == first.system
    corrupt = replace(c, tools=(c.tools[0], replace(c.tools[1], schema=b'replacement')))
    with pytest.raises(ValueError):
        build(s, t, corrupt, h, Request(c.identity, ('unused',)))
    with pytest.raises(ValueError):
        build(s, t, c, h, Request(c.identity, ('unknown',)))


def test_revision_time_and_output_limit_refusals_publish_no_request():
    args = fixture()
    s, t, c, h, r = args
    before = deepcopy(args)
    published = []
    good = build(*args)
    bad_calls = [
        (args[:-1] + (replace(r, identity=replace(c.identity, revision=8)),), {}),
        ((s, t, c, replace(h, identity=replace(c.identity, revision=8)), r), {}),
        (args, {'previous_logical_time': 11}),
        (args, {'logical_time': 9}),
        (args, {'limits': replace(Limits(), max_output_bytes=1)}),
        (args, {'max_input_bytes': good.input_bytes - 1}),
        (args, {'max_input_bytes': True}),
        ((s, replace(t, events=float('nan')), c, h, r), {}),
    ]
    for values, options in bad_calls:
        with pytest.raises(ValueError):
            published.append(build(*values, **options))
    assert published == [] and args == before
    assert build(*args, max_input_bytes=good.input_bytes) == good


def test_gateway_input_contains_only_system_and_user():
    args = fixture()
    result = build(*args)
    gateway = result.gateway_input
    assert type(gateway) is dict and set(gateway) == {'system', 'user'}
    assert all(type(value) is str for value in gateway.values())
    assert result.input_bytes == sum(len(v.encode()) for v in gateway.values())
    assert result.projection.identity == args[2].identity
    assert result.expansion.encoded == b'[]'
    assert 'granted' not in result.system
    assert 'sha256' not in result.user and 'logical_time' not in result.user
    gateway['user'] = 'caller mutation'
    assert result.gateway_input['user'] == result.user
    # Existing opt-out keeps precisely the original layout.
    legacy = args[0].build(args[1])
    assert json.loads(legacy['user'])['observations'] == args[1].observations
    assert 'tool_catalog' not in legacy['user']


@pytest.mark.parametrize('size', [0, -1, 16777217, None, 1.5])
def test_invalid_input_limits_refuse(size):
    with pytest.raises(ValueError):
        build(*fixture(), max_input_bytes=size)


def test_empty_catalog_and_first_request():
    s, t, _, _, _ = fixture()
    c = GrantedCatalog.from_tools('empty', 0, ())
    h = History(c.identity, 0, 0, True)
    result = build(s, t, c, h, Request(c.identity), logical_time=0,
                   previous_logical_time=None)
    assert catalog_text(result) == '[]'
    assert result.expansion.entries == ()

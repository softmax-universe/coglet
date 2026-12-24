"""Public-interface offline requests; no provider/cache-hit claims."""
from copy import deepcopy
from dataclasses import replace
import hashlib
import json

import pytest

from coglet_surface.compacted_planning import assemble, create_controller
from coglet_surface.planning_prompt import PromptTail, StablePrompt
from coglet_surface.prefix_compaction import (
    Occupancy, PrefixController, PrefixDecision as D, ProducedSummary,
)
from coglet_surface.projected_planning import assemble as projected
from coglet_surface.tool_deferral import (
    GrantedCatalog, History, Invocation, Limits, Request, Tool,
)


def inputs():
    raw = ' { "type" : "object", "description": "雪 é" }\n'.encode()
    other = b' { "required": [] }\n'
    catalog = GrantedCatalog.from_tools('local', 3, (
        Tool('used', raw, hashlib.sha256(raw).hexdigest()),
        Tool('deferred', other, hashlib.sha256(other).hexdigest()),
    ))
    stable = StablePrompt('planner α', 'Long standing instructions. ' * 30,
                          ('observe', 'request_schema'), {'type': 'object'})
    tail = PromptTail({'seen': ['雪']}, [{'step': 1}], ['plan'], 'current')
    history = History(catalog.identity, 0, 10, True, (Invocation('used', 2),))
    return stable, tail, catalog, history, Request(catalog.identity)


def controller(stable):
    system = stable.build(PromptTail(None, None, None, None))['system']
    # Keep the exact ordered kit and reply schema in the untouched suffix.
    cut = len(system[:system.index(',"kit":')].encode())
    return create_controller(stable, cut_bytes=cut, now_ms=0,
                             trusted_expires_ms=100)


def staged(stable):
    c = controller(stable)
    return c.stage(1, ProducedSummary(c.binding, 'Summary α'))


def build(c, *args, **kwargs):
    options = dict(occupancy=Occupancy(89, 100), logical_time=10,
                   previous_logical_time=9)
    options.update(kwargs)
    stable, tail, catalog, history, request = args
    history = replace(history, through=options['logical_time'])
    return assemble(c, stable, tail, catalog, history, request, **options)


def ordinary(*args, **kwargs):
    stable, tail, catalog, history, request = args
    now = kwargs.get('logical_time', 10)
    return projected(stable, tail, catalog, replace(history, through=now), request,
                     logical_time=now, previous_logical_time=9)


def check_tail_and_schemas(result, args):
    request = result.request
    assert request.user == ordinary(*args).user
    user = json.loads(result.gateway_input['user'])
    assert user['observations']['observations'] == args[1].observations
    assert (user['events'], user['goals'], user['program']) == (
        args[1].events, args[1].goals, args[1].program)
    catalog = json.loads(user['observations']['tool_catalog'])
    assert catalog[0]['schema'].encode() == args[2].tools[0].schema
    assert user['observations']['tool_catalog'].encode() == request.projection.encoded
    assert request.input_bytes == sum(len(s.encode()) for s in result.gateway_input.values())
    assert set(result.gateway_input) == {'system', 'user'}


def test_warm_request_preserves_exact_system_bytes():
    args = inputs()
    c = staged(args[0])
    before = c.snapshot()
    for now in (10, 50, 99):
        result = build(c, *args, logical_time=now)
        assert result.decision is D.PRESERVED
        assert result.gateway_input['system'].encode() == ordinary(*args).system.encode()
        assert result.request == ordinary(*args, logical_time=now)
        check_tail_and_schemas(result, args)
        c = result.controller
    assert before == staged(args[0]).snapshot()
    assert c.staged is not None and c.last_ms == 99
    # Fresh gateway maps do not let caller edits change the request.
    value = result.gateway_input
    value['system'] = 'replacement'
    assert result.gateway_input['system'] == result.request.system


@pytest.mark.parametrize('now,used', [(100, 89), (10, 90)])
def test_expiry_and_exact_ceiling_activate_summary_in_gateway_input(now, used):
    args = inputs()
    c = staged(args[0])
    result = build(c, *args, logical_time=now, occupancy=Occupancy(used, 100))
    suffix = c.source_prefix.encode()[c.source_cut_bytes:]
    assert result.decision is D.ACTIVATED
    assert result.gateway_input['system'].encode() == 'Summary α'.encode() + suffix
    assert result.controller.generation == 1 and result.controller.staged is None
    check_tail_and_schemas(result, args)
    # Requested expansion remains original pinned bytes, never summary content.
    args = args[:-1] + (Request(args[2].identity, ('deferred',)),)
    expanded = build(c, *args, occupancy=Occupancy(90, 100))
    rows = json.loads(json.loads(expanded.request.user)['observations']['tool_catalog'])
    assert rows[1]['schema'].encode() == args[2].tools[1].schema
    assert expanded.request.expansion.entries[0].schema == args[2].tools[1].schema


@pytest.mark.parametrize('now,used', [(100, 0), (10, 90)])
def test_missing_summary_at_ceiling_returns_no_submittable_request(now, used):
    args = inputs()
    c = controller(args[0])
    result = build(c, *args, logical_time=now, occupancy=Occupancy(used, 100))
    assert result.decision is D.NEEDS_SUMMARY
    assert result.request is None and result.gateway_input is None
    assert result.controller.last_ms == now and c.last_ms == 0
    resumed = result.controller.stage(now, ProducedSummary(result.controller.binding, 'ready'))
    assert build(resumed, *args, logical_time=now,
                 occupancy=Occupancy(used, 100)).decision is D.ACTIVATED


def test_changed_standing_prefix_refuses_stale_controller():
    args = inputs()
    c = staged(args[0])
    for current in (c, build(c, *args, occupancy=Occupancy(90, 100)).controller):
        before = current.snapshot()
        for change in (dict(identity='new'), dict(instructions='new'),
                       dict(kit=('request_schema', 'observe')),
                       dict(reply_schema={'type': 'array'})):
            with pytest.raises(ValueError, match='standing prefix'):
                build(current, replace(args[0], **change), *args[1:])
        assert current.snapshot() == before
    # Inputs remain caller-owned: in-place standing mutations also invalidate.
    args[0].reply_schema['extra'] = True
    with pytest.raises(ValueError, match='standing prefix'):
        build(c, *args)


def test_restored_controller_reproduces_request_and_catalog_projection():
    args = inputs()
    c = staged(args[0])
    for now, used in ((10, 89), (100, 89), (101, 90)):
        restored = PrefixController.restore(json.loads(json.dumps(c.snapshot())))
        actual = build(c, *args, logical_time=now, occupancy=Occupancy(used, 100))
        replay = build(restored, *args, logical_time=now, occupancy=Occupancy(used, 100))
        assert replay == actual
        assert replay.gateway_input == actual.gateway_input
        if actual.request is not None:
            assert replay.request.projection.encoded == actual.request.projection.encoded
            assert replay.request.expansion.encoded == actual.request.expansion.encoded
        c = actual.controller


def test_final_byte_limit_and_invalid_inputs_publish_nothing():
    args = inputs()
    c = staged(args[0])
    before = deepcopy((c.snapshot(), args))
    good = build(c, *args, occupancy=Occupancy(90, 100))
    size = good.request.input_bytes
    assert size < ordinary(*args).input_bytes
    assert build(c, *args, occupancy=Occupancy(90, 100), max_input_bytes=size) == good
    published = []
    bad = [dict(max_input_bytes=size - 1), dict(max_input_bytes=True),
           dict(logical_time=0, previous_logical_time=None),
           dict(previous_logical_time=11), dict(occupancy=None),
           dict(limits=replace(Limits(), max_output_bytes=1))]
    for options in bad:
        with pytest.raises(ValueError):
            published.append(build(c, *args, **options))
    assert not published and (c.snapshot(), args) == before
    with pytest.raises(ValueError):
        build(c, *args[:-1], Request(args[2].identity, ('unknown',)))
    with pytest.raises(ValueError):
        build(c, args[0], replace(args[1], events=float('nan')), *args[2:])
    # Final user is always current, not captured when the controller was created.
    changed = (args[0], replace(args[1], events=['latest'], program='new'), *args[2:])
    result = build(c, *changed, occupancy=Occupancy(90, 100))
    check_tail_and_schemas(result, changed)
    assert result.request.user != good.request.user


def test_opt_in_only_and_controller_type_and_cut_validation():
    import coglet_surface
    assert not hasattr(coglet_surface, 'CompactedPlanning')
    args = inputs()
    baseline = ordinary(*args)
    build(staged(args[0]), *args, occupancy=Occupancy(90, 100))
    assert ordinary(*args) == baseline
    with pytest.raises(ValueError, match='PrefixController'):
        build(None, *args)
    with pytest.raises(ValueError, match='StablePrompt'):
        create_controller(None, cut_bytes=1, now_ms=0, trusted_expires_ms=100)
    with pytest.raises(ValueError):
        create_controller(args[0], cut_bytes=0, now_ms=0, trusted_expires_ms=100)

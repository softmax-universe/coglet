"""Supplied-count arithmetic and whole-observation refusal contracts."""
from copy import deepcopy
from dataclasses import FrozenInstanceError, replace
import runpy
from pathlib import Path

import pytest

from coglet_surface import tool_overhead as t


def request(request_id="r", time=0, tools=(), calls=()):
    return t.Request(request_id, time, True, True, tools, calls)


def observation(*requests):
    return t.Observation("scope", "caller-tokenizer-v1", requests or (request(),))


def report(obs, window=t.Window(0, 10)):
    return t.account_tool_overhead(obs, window)


def test_hand_checked_arithmetic_repeated_calls_and_later_use():
    a, b, z = t.CatalogEntry("a", 10), t.CatalogEntry("b", 30), t.CatalogEntry("z", 0)
    obs = observation(
        request("r1", 0, [b, a, z], [t.Invocation("i1", "b"), t.Invocation("i2", "b")]),
        request("r2", 1, [a, b], [t.Invocation("i3", "a")]),
        request("r3", 2, [a]),
    )
    got = report(obs)
    assert got.tools == (
        t.ToolRow("a", 10, t.Counts(3, 1, 1, 2, 30, 20)),
        t.ToolRow("b", 30, t.Counts(2, 2, 1, 1, 60, 30)),
        t.ToolRow("z", 0, t.Counts(1, 0, 0, 1, 0, 0)),
    )
    assert got.totals == t.Counts(6, 3, 2, 4, 90, 50)
    assert (got.validated_requests, got.selected_requests) == (3, 3)
    assert got.accounting_basis == "caller_supplied_schema_token_counts"
    assert got.measured_provider_savings is None


def test_empty_catalog_empty_window_and_empty_observation_refusal():
    assert report(observation()).totals == t.Counts()
    got = report(observation(request(tools=[t.CatalogEntry("a", 3)])), t.Window(1, 2))
    assert got.tools == () and got.totals == t.Counts()
    assert got.selected_requests == 0 and got.validated_requests == 1
    assert got.measured_provider_savings is None
    with pytest.raises(t.ToolOverheadRefused):
        report(t.Observation("scope", "basis", ()))


def test_window_is_half_open_and_equal_times_are_allowed():
    obs = observation(*(request(f"r{i}", time, [t.CatalogEntry("a", 5)])
                        for i, time in enumerate([0, 1, 1, 2])))
    got = report(obs, t.Window(1, 2))
    assert got.selected_requests == 2
    assert got.totals == t.Counts(2, 0, 0, 2, 10, 10)
    assert report(observation(request(time=t.MAX_TIME)),
                  t.Window(t.MAX_TIME - 1, t.MAX_TIME)).selected_requests == 0


def test_repeatability_ordering_no_mutation_and_detached_immutable_result():
    tools = [t.CatalogEntry("z", 7), t.CatalogEntry("A", 2)]
    requests = [request(tools=tools)]
    obs = t.Observation("scope", "basis", requests)
    before = deepcopy(obs)
    got = report(obs)
    assert got == report(obs) and obs == before
    assert [row.tool_id for row in got.tools] == ["A", "z"]
    reversed_obs = replace(obs, requests=[request(tools=list(reversed(tools)))])
    assert got == report(reversed_obs)
    tools.clear()
    requests.clear()
    assert got.totals.supplied_schema_tokens == 9
    with pytest.raises(FrozenInstanceError):
        got.totals.exposures = 999


@pytest.mark.parametrize("bad", [True, False, -1, 1.0, "1", None, 1 << 64])
def test_exact_integer_types_and_numeric_bounds(bad):
    for obs, window in [
        (observation(request(time=bad)), t.Window(0, 10)),
        (observation(request(tools=[t.CatalogEntry("a", bad)])), t.Window(0, 10)),
        (observation(), t.Window(bad, 10)),
        (observation(), t.Window(0, bad)),
    ]:
        with pytest.raises(t.ToolOverheadRefused):
            report(obs, window)


@pytest.mark.parametrize("window", [t.Window(1, 1), t.Window(2, 1),
                                      t.Window(0, t.MAX_TIME + 1)])
def test_invalid_windows(window):
    with pytest.raises(t.ToolOverheadRefused):
        report(observation(), window)


@pytest.mark.parametrize("bad", ["", "a" * 129, "has space", "a/b", "é", "a\n", None, 42])
def test_invalid_ids_in_every_identity_position(bad):
    variants = [
        t.Observation(bad, "basis", [request()]),
        t.Observation("scope", bad, [request()]),
        observation(request(request_id=bad)),
        observation(request(tools=[t.CatalogEntry(bad, 1)])),
        observation(request(tools=[t.CatalogEntry("a", 1)], calls=[t.Invocation(bad, "a")])),
        observation(request(calls=[t.Invocation("i", bad)])),
    ]
    for obs in variants:
        with pytest.raises(t.ToolOverheadRefused):
            report(obs)


def test_exact_id_and_numeric_limits():
    identity = "Az09_.:-" * 16
    obs = t.Observation(identity, identity, [request(identity, t.MAX_TIME - 1,
                        [t.CatalogEntry(identity, t.MAX_SCHEMA_TOKENS)],
                        [t.Invocation(identity, identity)])])
    assert report(obs, t.Window(0, t.MAX_TIME)).totals.supplied_schema_tokens == t.MAX_SCHEMA_TOKENS
    for obs in [observation(request(time=t.MAX_TIME + 1)),
                observation(request(tools=[t.CatalogEntry("a", t.MAX_SCHEMA_TOKENS + 1)]))]:
        with pytest.raises(t.ToolOverheadRefused):
            report(obs)


@pytest.mark.parametrize("flag", [False, 0, 1, "true", None])
def test_completeness_requires_true_boolean(flag):
    for name in ["catalog_complete", "invocations_complete"]:
        with pytest.raises(t.ToolOverheadRefused):
            report(observation(replace(request(), **{name: flag})))


def test_duplicates_inconsistency_absent_calls_and_time_order_refuse_even_outside_window():
    a = t.CatalogEntry("a", 2)
    i = t.Invocation("i", "a")
    invalid = [
        observation(request(), request()),
        observation(request(tools=[a, a])),
        observation(request(tools=[a], calls=[i, i])),
        observation(request("r1", 0, [a], [i]), request("r2", 1, [a], [i])),
        observation(request("r1", 0, [a]), request("r2", 1, [t.CatalogEntry("a", 3)])),
        observation(request(calls=[i])),
        observation(request("r1", 2), request("r2", 1)),
    ]
    for obs in invalid:
        with pytest.raises(t.ToolOverheadRefused):
            report(obs, t.Window(8, 9))


def test_exact_request_limit_and_one_over():
    requests = [request(f"r{i}") for i in range(t.MAX_REQUESTS)]
    assert report(t.Observation("s", "b", requests)).validated_requests == t.MAX_REQUESTS
    requests.append(request("over"))
    with pytest.raises(t.ToolOverheadRefused):
        report(t.Observation("s", "b", requests))


def test_exact_per_request_limits_and_one_over():
    tools = [t.CatalogEntry(f"t{i}", 1) for i in range(t.MAX_TOOLS_PER_REQUEST)]
    calls = [t.Invocation(f"i{i}", "t0") for i in range(t.MAX_INVOCATIONS_PER_REQUEST)]
    assert report(observation(request(tools=tools, calls=calls))).totals.invocations == 256
    for r in [request(tools=tools + [t.CatalogEntry("over", 1)]),
              request(tools=tools, calls=calls + [t.Invocation("over", "t0")])]:
        with pytest.raises(t.ToolOverheadRefused):
            report(observation(r))


def test_exact_distinct_tool_limit_and_one_over():
    tools = [t.CatalogEntry(f"t{i}", 1) for i in range(t.MAX_DISTINCT_TOOLS)]
    requests = [request(f"r{i}", tools=tools[i:i + 128]) for i in range(0, len(tools), 128)]
    assert len(report(observation(*requests)).tools) == t.MAX_DISTINCT_TOOLS
    requests.append(request("over", tools=[t.CatalogEntry("over", 1)]))
    with pytest.raises(t.ToolOverheadRefused):
        report(observation(*requests), t.Window(8, 9))


def test_overflow_guard_for_every_counter_and_atomic_refusal():
    # Legal observation bounds cannot reach i64 overflow (token total <=1.28e15).
    # Exercise the defensive checked-add helper directly, without relaxing caps.
    for field in t.Counts.__dataclass_fields__:
        left = replace(t.Counts(), **{field: t.MAX_TOTAL})
        assert t._add(left, t.Counts()) == left
        with pytest.raises(t.ToolOverheadRefused):
            t._add(left, replace(t.Counts(), **{field: 1}))
        assert getattr(left, field) == t.MAX_TOTAL


def test_wrong_record_types_and_unbounded_iterables_refused_without_consumption():
    def stream():
        pytest.fail("must not consume unbounded iterables")
        yield request()
    variants = [None, {}, t.Observation("s", "b", stream()),
                t.Observation("s", "b", [None]),
                observation(request(tools=[{}])), observation(request(calls=[{}])),
                observation(request(tools=stream())), observation(request(calls=stream()))]
    for obs in variants:
        with pytest.raises(t.ToolOverheadRefused):
            report(obs)
    with pytest.raises(t.ToolOverheadRefused):
        report(observation(), None)


def test_executable_example(capsys):
    runpy.run_path(str(Path(__file__).parents[1] / "examples/tool_overhead.py"), run_name="__main__")
    assert "Unused supplied schema tokens: 50" in capsys.readouterr().out

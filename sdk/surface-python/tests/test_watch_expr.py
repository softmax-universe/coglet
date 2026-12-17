"""Read-only shared expression parity and bounded refusal."""
import copy
import json
from pathlib import Path

import pytest

from coglet_surface.watch_expr import (
    Budget, Exhausted, Invalid, Limits, MissingKernel, evaluate, score,
)


def lit(value):
    return {"op": "Literal", "value": value}


def read(pointer):
    return {"op": "Read", "pointer": pointer}


def test_shared_expression_corpus_matches_exprs_json():
    path = Path(__file__).resolve().parents[2] / "fast-loop/tests/fixtures/exprs.json"
    cases = json.loads(path.read_text())
    assert len(cases) >= 13
    for case in cases:
        before = copy.deepcopy(case)
        if case["invalid"]:
            for _ in range(2):
                with pytest.raises(Invalid):
                    evaluate(case["expr"], case["observation"])
        else:
            for _ in range(2):
                assert evaluate(case["expr"], case["observation"]) == case["expected"], case["name"]
        assert case == before


def test_changed_without_previous_is_false():
    assert evaluate({"op": "Changed", "expr": read("/missing")}, {}) is False
    assert evaluate({"op": "Changed", "expr": read("/x")}, {"x": 2}, previous={"x": 1}) is True
    assert evaluate({"op": "Changed", "expr": read("/x")}, {"x": 1}, previous={"x": 1}) is False
    assert evaluate({"op": "Changed", "expr": read("")}, 1, previous=None) is True
    assert evaluate({"op": "Changed", "expr": read("")}, None, previous=None) is False


def test_missing_kernel_refuses():
    with pytest.raises(MissingKernel) as error:
        evaluate({"op": "Call", "name": "distance", "args": [lit(1)]}, {})
    assert error.value.name == "distance"


def test_budget_exhaustion_leaves_value_unmutated():
    expr = {"op": "Filter", "list": read("/items"), "predicate": lit(True)}
    observation = {"items": [{"text": "snow ☃", "n": i} for i in range(5)]}
    previous = {"items": []}
    before = copy.deepcopy((expr, observation, previous))
    # Every inadequate operation allowance refuses without changing any input.
    for limit in range(1500):
        try:
            result = evaluate(expr, observation, previous=previous,
                              limits=Limits(max_operations=limit))
        except Exhausted:
            assert (expr, observation, previous) == before
        else:
            assert result == observation["items"]
            result[0]["n"] = 99
            assert (expr, observation, previous) == before
            break
    else:
        pytest.fail("no successful budget within expected bound")


@pytest.mark.parametrize("which", ["expr", "observation", "previous", "kernel"])
def test_oversized_and_nested_refusal(which):
    nested = None
    for _ in range(100):
        nested = [nested]
    for value, error in [(nested, Invalid), ("x" * 1001, Exhausted)]:
        expr, obs, prev, kernels = lit(1), {}, None, None
        if which == "expr":
            expr = lit(value)
        elif which == "observation":
            obs = value
        elif which == "previous":
            prev = value
        else:
            expr = {"op": "Call", "name": "test", "args": []}
            kernels = {"test": lambda args, budget: value}
        with pytest.raises(error):
            evaluate(expr, obs, previous=prev, kernels=kernels,
                     limits=Limits(max_input_bytes=1000, max_output_bytes=1000))


def test_node_output_and_ast_depth_limits():
    with pytest.raises(Exhausted):
        evaluate(lit(1), [None] * 100, limits=Limits(max_nodes=50))
    with pytest.raises(Exhausted):
        evaluate(lit("1234"), {}, limits=Limits(max_output_bytes=5))
    expr = lit(True)
    for _ in range(70):
        expr = {"op": "Not", "expr": expr}
    with pytest.raises(Invalid):
        evaluate(expr, {})
    cycle = []
    cycle.append(cycle)
    with pytest.raises(Invalid):
        evaluate(lit(1), cycle)


def test_trusted_kernels_receive_detached_args_and_shared_budget():
    value = {"list": [1]}
    expr = {"op": "Call", "name": "test", "args": [read("")]}

    def kernel(args, budget):
        budget.charge(5)
        args[0]["list"].append(2)
        return args[0]

    assert evaluate(expr, value, kernels={"test": kernel}) == {"list": [1, 2]}
    assert value == {"list": [1]}

    def costly(args, budget):
        budget.charge(1_000_001)
        pytest.fail("work must not happen after refused charge")

    with pytest.raises(Exhausted):
        evaluate(expr, value, kernels={"test": costly})


@pytest.mark.parametrize("value", [0, 1, [], {}, "", None])
def test_boolean_operations_are_strict(value):
    with pytest.raises(Invalid):
        evaluate({"op": "Not", "expr": lit(value)}, {})


def test_json_equality_is_type_strict_recursively():
    for left, right in [(True, 1), ([False], [0]), ({"a": True}, {"a": 1})]:
        assert evaluate({"op": "Eq", "left": lit(left), "right": lit(right)}, {}) is False
    assert evaluate({"op": "Eq", "left": lit({"a": 1, "b": 2}),
                     "right": lit({"b": 2, "a": 1})}, {}) is True


def test_short_circuit_and_empty_list_semantics():
    missing = read("/missing")
    assert evaluate({"op": "All", "exprs": [lit(False), missing]}, {}) is False
    assert evaluate({"op": "Any", "exprs": [lit(True), missing]}, {}) is True
    assert evaluate({"op": "All", "exprs": []}, {}) is True
    assert evaluate({"op": "Any", "exprs": []}, {}) is False
    assert evaluate({"op": "MinBy", "list": lit([]), "key": missing}, {}) is None
    assert evaluate({"op": "Some", "list": lit([]), "predicate": missing}, {}) is False


@pytest.mark.parametrize("pointer, expected", [("/a~1b/~0", 3), ("/list/0", 7), ("/", 4)])
def test_json_pointers(pointer, expected):
    assert evaluate(read(pointer), {"a/b": {"~": 3}, "list": [7], "": 4}) == expected


@pytest.mark.parametrize("pointer", ["/list/00", "/list/+0", "/list/-", "/list/١", "/list/1", "list"])
def test_invalid_json_pointers(pointer):
    with pytest.raises(Invalid):
        evaluate(read(pointer), {"list": [7]})


@pytest.mark.parametrize("expr", [
    {}, {"op": "unknown"}, {"op": "Literal", "value": 1, "extra": 2},
    {"op": "All", "exprs": [True]}, {"op": "Read", "pointer": 0},
    {"op": "Call", "name": 1, "args": []}, {"op": "All", "exprs": {}},
])
def test_invalid_grammar_refuses(expr):
    with pytest.raises(Invalid):
        evaluate(expr, {})


@pytest.mark.parametrize("value", [1.0, float("nan"), 1 << 64, -(1 << 63) - 1,
                                   {1: "bad key"}, (1,), object(), "\ud800"])
def test_non_json_and_out_of_range_values_refuse(value):
    with pytest.raises(Invalid):
        evaluate(lit(value), {})


def test_score_and_integer_boundaries():
    assert [score(v) for v in [False, True, 0, 1000]] == [0, 510, 0, 1000]
    for value in [-1, 1001, 0.5, "true", None]:
        with pytest.raises(Invalid):
            score(value)
    for value in [True, (1 << 63), -(1 << 63) - 1]:
        with pytest.raises(Invalid):
            evaluate({"op": "Lt", "left": lit(value), "right": lit(0)}, {})
    assert evaluate(lit((1 << 64) - 1), {}) == (1 << 64) - 1


def test_limits_and_budget_validation():
    for kwargs in [{"max_operations": -1}, {"max_nodes": True}, {"max_depth": 65}]:
        with pytest.raises(Invalid):
            Limits(**kwargs)
    meter = Budget(2)
    meter.charge(2)
    assert meter.used == 2
    with pytest.raises(Exhausted):
        meter.charge()
    assert meter.used == 2
    with pytest.raises(Invalid):
        meter.charge(-1)

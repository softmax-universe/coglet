"""Literal parity with Rust prompt_prefix and PR911 Swift/Go fixtures.

The helper is imported directly; package exports and provider paths are unchanged.
"""
from copy import deepcopy
from dataclasses import replace
import json

import pytest

from coglet_surface.planning_prompt import PromptTail, StablePrompt


SYSTEM = ('{"identity":"planner é","instructions":"Use the kit. Return only the '
          'fixed reply schema.","kit":["walk","look"],"reply_schema":'
          '{"required":["steps"],"type":"object"}}')
USER1 = ('{"observations":{"tick":1},"events":[1],"goals":["goal 1"],'
         '"program":{"cursor":1}}')
USER2 = ('{"observations":{"tick":2},"events":[2],"goals":["goal 2"],'
         '"program":{"cursor":2}}')
ESCAPED = (r'{"identity":"planner é","instructions":"Say \"hi\".\nThen plan.",'
           r'"kit":["walk","look"],"reply_schema":{"nested":{"a":"café",'
           r'"z":"line\nnext","é":"ok"},"quote":"say \"hi\"","type":"object"}}')


def stable():
    return StablePrompt("planner é", "Use the kit. Return only the fixed reply schema.",
                        ["walk", "look"], {"type": "object", "required": ["steps"]})


def tail(n=1):
    return PromptTail({"tick": n}, [n], [f"goal {n}"], {"cursor": n})


def test_volatile_tail_preserves_exact_system_bytes():
    first, second = stable().build(tail()), stable().build(tail(2))
    assert first["system"].encode() == second["system"].encode() == SYSTEM.encode()
    assert first["user"] == USER1
    assert second["user"] == USER2
    # Each tail field independently varies without leaking into system.
    for field in ("observations", "events", "goals", "program"):
        changed = stable().build(replace(tail(), **{field: "new"}))
        assert changed["system"] == SYSTEM
        assert changed["user"] != USER1


def test_kit_order_and_schema_changes_alter_system():
    original = stable()
    for changed in (replace(original, kit=["look", "walk"]),
                    replace(original, kit=["walk", "walk", "look"]),
                    replace(original, reply_schema={"required": ["acts"], "type": "object"}),
                    replace(original, identity="other"),
                    replace(original, instructions="other")):
        result = changed.build(tail())
        assert result["system"] != SYSTEM
        assert result["user"] == USER1
    assert replace(original, kit=("walk", "look")).build(tail())["system"] == SYSTEM


def test_unicode_escaping_and_nested_schema_are_deterministic():
    schema = {"type": "object", "nested": {"z": "line\nnext", "a": "café", "é": "ok"},
              "quote": 'say "hi"'}
    prompt = replace(stable(), instructions='Say "hi".\nThen plan.', reply_schema=schema)
    assert prompt.build(tail()) == {"system": ESCAPED, "user": USER1}
    reordered = {"quote": schema["quote"], "nested": dict(reversed(list(schema["nested"].items()))),
                 "type": "object"}
    assert replace(prompt, reply_schema=reordered).build(tail())["system"] == ESCAPED
    # Scalar sorting differs from UTF-16 ordering for these keys; no normalization.
    nested = {"😀": [None, True, False, -2**63, 2**63-1], "\ue000": "e\u0301",
              "é": "\"\\/\b\f\n\r\t\x00\x1f<>\u2028\u2029"}
    result = replace(stable(), reply_schema=nested).build(tail())
    expected_schema = ('{"é":"\\\"\\\\/\\b\\f\\n\\r\\t\\u0000\\u001f<>\u2028\u2029",'
                       '"\ue000":"e\u0301","😀":[null,true,false,-9223372036854775808,'
                       '9223372036854775807]}')
    assert result["system"].endswith('"reply_schema":' + expected_schema + '}')
    assert json.loads(result["system"])["reply_schema"] == nested
    for _ in range(3):
        assert replace(stable(), reply_schema=dict(reversed(list(nested.items())))).build(tail()) == result
    assert replace(stable(), reply_schema=[]).build(PromptTail(nested, (), None, False))["user"] == (
        '{"observations":' + expected_schema + ',"events":[],"goals":null,"program":false}')


def test_builder_returns_exactly_system_and_user_strings():
    result = stable().build(tail())
    assert type(result) is dict
    assert set(result) == {"system", "user"}
    assert all(type(value) is str for value in result.values())
    assert result == {"system": SYSTEM, "user": USER1}
    result["system"] = "mutated result"
    assert stable().build(tail()) == {"system": SYSTEM, "user": USER1}


class HostileDict(dict):
    def __iter__(self):
        raise AssertionError("custom container callback invoked")


@pytest.mark.parametrize("invalid", [float("nan"), float("inf"), 1.0, b"bytes", {1: "key"},
                                      {"\ud800": None}, "\udfff", {"deep": ["\ud800"]},
                                      {1, 2}, object(), 2**63, -2**63-1, HostileDict()])
def test_invalid_values_refuse_without_mutating_inputs(invalid):
    prompt, context = stable(), tail()
    saved_prompt, saved_tail = deepcopy(prompt), deepcopy(context)
    for bad_prompt, bad_tail in (
        (replace(prompt, reply_schema=invalid), context),
        (prompt, replace(context, observations=invalid)),
        (prompt, replace(context, events=invalid)),
        (prompt, replace(context, goals=invalid)),
        (prompt, replace(context, program=invalid)),
        (replace(prompt, identity=invalid), context),
        (replace(prompt, instructions=invalid), context),
        (replace(prompt, kit=[invalid]), context),
    ):
        with pytest.raises(ValueError):
            bad_prompt.build(bad_tail)
    assert prompt == saved_prompt
    assert context == saved_tail
    assert prompt.build(context) == {"system": SYSTEM, "user": USER1}


def test_cycles_and_unordered_kits_refuse_without_mutation():
    array = []
    array.append(array)
    mapping = {"self": None}
    mapping["self"] = mapping
    for cycle in (array, mapping):
        with pytest.raises(ValueError, match="cyclic"):
            replace(stable(), reply_schema=cycle).build(tail())
    assert array[0] is array and mapping["self"] is mapping
    for kit in ("walk", {"walk", "look"}, {"walk": None}, iter(["walk"]), None):
        with pytest.raises(ValueError):
            replace(stable(), kit=kit).build(tail())
    with pytest.raises(ValueError):
        stable().build({"observations": None})
    shared = {"a": [1]}
    before = deepcopy(shared)
    assert json.loads(replace(stable(), reply_schema=[shared, shared]).build(tail())["system"])["reply_schema"] == [before, before]
    assert shared == before

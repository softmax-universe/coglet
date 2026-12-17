import json
from pathlib import Path
import subprocess
import sys

import pytest

from coglet_surface.think_hygiene import (
    MAX_CALL_BYTES, MAX_CALLS, MAX_DEPTH, MAX_HISTORY_BYTES, MAX_INTEGER,
    MAX_NODES, MAX_REPLY_BYTES, MAX_WORK, MIN_INTEGER, Refused,
    ReplyDecision, Think,
)


def state(t):
    return t.used, t.remaining, t.call_count, t.history_bytes, t.stopped


def refuses(t, reason, operation):
    before = state(t)
    with pytest.raises(Refused) as error:
        operation()
    assert error.value.reason == reason
    assert state(t) == before


def test_reordered_keys_refuse_duplicate_call():
    t = Think(MAX_WORK)
    t.admit_tool("write", {"b": [{"y": 2, "x": 1}], "a": True})
    refuses(t, "duplicate_tool", lambda: t.admit_tool(
        "write", {"a": True, "b": [{"x": 1, "y": 2}]}))
    refuses(t, "duplicate_tool", lambda: t.admit_tool_json(
        "write", '{"a":true,"b":[{"x":1,"y":2}]}'))
    t.admit_tool("read", {"a": True, "b": [{"x": 1, "y": 2}]})
    # The retained key is detached from subsequent caller mutation.
    args = [1]
    t.admit_tool("mutable", args)
    args.append(2)
    refuses(t, "duplicate_tool", lambda: t.admit_tool("mutable", [1]))


def test_refusal_preserves_budget_and_history():
    t = Think(200)
    t.admit_tool("x", {})
    t.charge_thinking(100)  # repair shares the same budget
    refuses(t, "duplicate_tool", lambda: t.admit_tool("x", {}))
    refuses(t, "invalid_call", lambda: t.admit_tool("", {}))
    refuses(t, "limit", lambda: t.admit_tool("x", "a" * MAX_CALL_BYTES))
    refuses(t, "budget", lambda: t.admit_tool("y", "a" * 100))
    refuses(t, "budget", lambda: t.recall(list(range(100))))
    refuses(t, "budget", lambda: t.check_reply("not enough work"))
    refuses(t, "budget", lambda: t.charge_thinking(201))
    assert t.call_count == 1


def test_empty_recall_is_explicit():
    t = Think(10)
    empty = t.recall([])
    assert empty.found_nothing and empty.results == ()
    assert empty.message == "Recall found nothing."
    found = t.recall([None, "item"])
    assert not found.found_nothing and found.message is None
    assert found.results == (None, "item") and t.used == 4
    refuses(t, "limit", lambda: t.recall([0] * (MAX_NODES + 1)))
    refuses(t, "invalid_call", lambda: t.recall(iter([])))


def test_repeated_streaming_reply_latches_stop():
    t = Think(MAX_WORK)
    assert t.check_reply("intro: ab") is ReplyDecision.CONTINUE
    assert t.check_reply("intro: abab") is ReplyDecision.CONTINUE
    assert t.check_reply("intro: ababab") is ReplyDecision.STOP
    assert t.stopped
    for operation in (lambda: t.check_reply("different"), lambda: t.recall([]),
                      lambda: t.admit_tool("x", {}), lambda: t.charge_thinking(0),
                      lambda: t.admit_tool_json("x", "{}")):
        refuses(t, "stopped", operation)


def test_new_think_is_only_reset():
    t = Think(MAX_WORK)
    t.admit_tool("effect", {})
    try:
        raise RuntimeError("downstream dispatch may have entered")
    except RuntimeError:
        pass
    refuses(t, "duplicate_tool", lambda: t.admit_tool("effect", {}))
    t.recall([])
    t.check_reply("ordinary reply")
    refuses(t, "duplicate_tool", lambda: t.admit_tool("effect", {}))
    t.check_reply("!!!")
    fresh = Think(MAX_WORK)
    assert fresh.used == fresh.call_count == fresh.history_bytes == 0
    assert not fresh.stopped
    fresh.admit_tool("effect", {})
    assert t.stopped and t.call_count == 1
    for name in ("used", "remaining", "call_count", "history_bytes", "stopped"):
        with pytest.raises(AttributeError):
            setattr(t, name, 0)
    assert not hasattr(t, "reset")


@pytest.mark.parametrize("value", [None, False, True, 0, 1, "0", "1", [], {}, [1, 2], [2, 1]])
def test_json_types_and_array_order_remain_distinct(value):
    t = Think(MAX_WORK)
    values = [None, False, True, 0, 1, "0", "1", [], {}, [1, 2], [2, 1]]
    for item in values:
        t.admit_tool("x", item)
    assert t.call_count == len(values)
    refuses(t, "duplicate_tool", lambda: t.admit_tool("x", value))


@pytest.mark.parametrize("value", [MIN_INTEGER, MAX_INTEGER, 2**53 + 1, 2**53])
def test_exact_numeric_precision(value):
    t = Think(MAX_WORK)
    t.admit_tool_json("n", str(value))
    refuses(t, "duplicate_tool", lambda: t.admit_tool("n", value))
    t.admit_tool("n", value - 1 if value > MIN_INTEGER else value + 1)


@pytest.mark.parametrize("value", [1.0, float("nan"), float("inf"), -float("inf"),
                                    MIN_INTEGER - 1, MAX_INTEGER + 1, 10**500,
                                    {1: "key"}, (1,), object(), "\ud800"])
def test_invalid_profile_preserves_state(value):
    t = Think(MAX_WORK)
    refuses(t, "invalid_call", lambda: t.admit_tool("n", value))


@pytest.mark.parametrize("text", ['1.0', '1e0', '-0.0', '1e999', 'NaN', 'Infinity',
                                   str(MAX_INTEGER + 1), str(MIN_INTEGER - 1),
                                   '9' * 200, '{"a":1,"a":2}', '{"a":{"x":1,"x":2}}',
                                   '{', 'true false', '"\\udfff"'])
def test_raw_numeric_and_ambiguous_json_refused(text):
    t = Think(MAX_WORK)
    refuses(t, "invalid_call", lambda: t.admit_tool_json("x", text))


def test_integer_zero_and_subclasses():
    t = Think(MAX_WORK)
    t.admit_tool_json("x", "-0")
    refuses(t, "duplicate_tool", lambda: t.admit_tool("x", 0))
    class Int(int):
        pass
    refuses(t, "invalid_call", lambda: t.admit_tool("x", Int(1)))


def test_depth_and_nodes_boundaries():
    t = Think(MAX_WORK)
    tree = None
    for _ in range(MAX_DEPTH):
        tree = [tree]
    t.admit_tool("depth", tree)
    refuses(t, "limit", lambda: t.admit_tool("depth", [tree]))
    t.admit_tool("nodes", [None] * (MAX_NODES - 1))
    refuses(t, "limit", lambda: t.admit_tool("nodes", [None] * MAX_NODES))
    cycle = []
    cycle.append(cycle)
    refuses(t, "limit", lambda: t.admit_tool("cycle", cycle))
    refuses(t, "limit", lambda: t.admit_tool_json("depth", '[' * 17 + '0' + ']' * 17))
    # Decoder nesting is bounded independently of the interpreter recursion limit.
    refuses(t, "limit", lambda: t.admit_tool_json("depth", '[' * 1500 + ']' * 1500))


def test_utf8_call_bytes_and_json_escaping_boundaries():
    t = Think(MAX_WORK)
    # ["t",""] consumes 8 bytes of canonical framing.
    text = "é" * ((MAX_CALL_BYTES - 8) // 2)
    t.admit_tool("t", text)
    assert t.history_bytes == MAX_CALL_BYTES
    refuses(t, "limit", lambda: t.admit_tool("t", text + "a"))
    refuses(t, "limit", lambda: t.admit_tool("é" * MAX_CALL_BYTES, None))
    refuses(t, "limit", lambda: t.admit_tool("t", "\n" * MAX_CALL_BYTES))
    refuses(t, "limit", lambda: t.admit_tool_json("t", " " * (MAX_CALL_BYTES + 1)))
    # Canonical equivalence for escape forms, but not Unicode normalization.
    t.admit_tool_json("unicode", '"\\u00e9"')
    refuses(t, "duplicate_tool", lambda: t.admit_tool("unicode", "é"))
    t.admit_tool("unicode", "e\u0301")


def test_call_and_history_capacity_do_not_evict():
    t = Think(MAX_WORK)
    for i in range(MAX_CALLS):
        t.admit_tool("x", i)
    refuses(t, "limit", lambda: t.admit_tool("x", MAX_CALLS))
    refuses(t, "duplicate_tool", lambda: t.admit_tool("x", 0))
    t = Think(MAX_WORK)
    for i in range(MAX_HISTORY_BYTES // MAX_CALL_BYTES):
        t.admit_tool(str(i), "a" * (MAX_CALL_BYTES - 8))
    assert t.history_bytes == MAX_HISTORY_BYTES
    refuses(t, "limit", lambda: t.admit_tool("extra", None))
    refuses(t, "duplicate_tool", lambda: t.admit_tool("0", "a" * (MAX_CALL_BYTES - 8)))


def test_utf8_reply_and_repeat_boundaries():
    # Runs are whole UTF-8 substrings, not partial codepoints or normalized text.
    for text in ("ééé", "🙂🙂🙂", "a" * 3, "é" * 16 * 3):
        assert Think(MAX_WORK).check_reply(text) is ReplyDecision.STOP
    run = "abcdefghijklmnopqrstuvwxyzABCDEFG"  # 33 distinct ASCII bytes
    assert Think(MAX_WORK).check_reply(run * 3) is ReplyDecision.CONTINUE
    t = Think(MAX_WORK)
    assert t.check_reply("") is ReplyDecision.CONTINUE
    text = ("ab" * (MAX_REPLY_BYTES // 2))
    assert t.check_reply(text) is ReplyDecision.STOP  # exactly at byte limit
    t = Think(MAX_WORK)
    refuses(t, "limit", lambda: t.check_reply("é" * (MAX_REPLY_BYTES // 2 + 1)))
    refuses(t, "invalid_call", lambda: t.check_reply("\ud800"))
    assert not t.stopped
    exact_work = len("!!!") * 32 * 3 + 1
    t = Think(exact_work - 1)
    refuses(t, "budget", lambda: t.check_reply("!!!"))
    t = Think(exact_work)
    assert t.check_reply("!!!") is ReplyDecision.STOP and t.remaining == 0


@pytest.mark.parametrize("budget", [-1, MAX_WORK + 1, True, 1.0])
def test_budget_input_is_exact_and_finite(budget):
    with pytest.raises(Refused):
        Think(budget)
    t = Think(1)
    refuses(t, "invalid_call", lambda: t.charge_thinking(budget))


def test_executable_caller():
    root = Path(__file__).resolve().parents[1]
    result = subprocess.run([sys.executable, str(root / "examples/think_hygiene.py")],
                            cwd=root, text=True, capture_output=True, check=True)
    assert result.stdout.strip() == (
        "duplicate_effects=0 admitted_effects=1 stopped_reply_withheld=true")

"""Ideas/vectors ported from fast-loop/tests/attention_context.rs, not external code."""
from dataclasses import FrozenInstanceError, replace
import json

import pytest

from coglet_surface.attention_context import (
    Attention, AttentionRefused, Fragment, Limits, Prompt,
)


def f(text):
    return Fragment(text, len(text.encode("utf-8")))


def attention(limits=None):
    return Attention(limits or Limits(), f("SYSTEM\n"), f("PRESENCE\n"))


def refused(a, call):
    before = a.state_bytes()
    with pytest.raises(AttentionRefused):
        call()
    assert a.state_bytes() == before


def test_late_note_preserves_new_events():
    # Exact late/duplicate vector and expected prompt from the Rust behavior test.
    a = attention()
    assert a.event(1, f("old\n")) == 1
    summary = a.begin(2)
    assert (summary.generation, summary.first, summary.through,
            summary.prompt, summary.tokens) == (1, 1, 1, "old\n", 4)
    later = a.event(3, f("later\n"))
    a.complete(4, summary.generation, f("NOTE 1\n"))
    assert [e.seq for e in a.snapshot.recent] == [later]
    assert a.prompt(4) == Prompt("SYSTEM\nPRESENCE\nNOTE 1\nlater\n", 29)
    refused(a, lambda: a.complete(100, summary.generation, f("duplicate\n")))
    # A late completion is valid even if the snapshot's raw events have expired.
    s = a.begin(5)
    a.event(30_000_000, f("new\n"))
    a.complete(30_000_001, s.generation, f("late\n"))
    assert [e.fragment.text for e in a.snapshot.recent] == ["new\n"]
    assert s.prompt == "later\n"


def test_rollover_requires_acknowledgment():
    a = attention()
    for n in range(1, 5):
        a.event(n, f("event\n"))
        summary = a.begin(n)
        a.complete(n, summary.generation, f(f"NOTE {n}\n"))
    assert [n.generation for n in a.snapshot.notes] == [1, 2, 3]
    rollover = a.rollover
    assert (rollover.oldest.generation, rollover.replacement.generation) == (1, 4)
    assert rollover.oldest.fragment.text == "NOTE 1\n"
    assert a.snapshot.recent[0].fragment.text == "event\n"
    later = a.event(5, f("newer\n"))
    assert "NOTE 4\n" not in a.prompt(5).text
    for old, new, persisted in [(1, 4, False), (2, 4, True), (1, 3, True),
                                (True, 4, True), (1, True, True), (1, 4, 1)]:
        refused(a, lambda: a.acknowledge(999, old, new, persisted=persisted))
    refused(a, lambda: a.begin(999))
    refused(a, lambda: a.complete(999, 4, f("duplicate\n")))
    a.acknowledge(6, 1, 4, persisted=True)
    assert [n.generation for n in a.snapshot.notes] == [2, 3, 4]
    assert [e.seq for e in a.snapshot.recent] == [later]
    assert a.rollover is None
    refused(a, lambda: a.acknowledge(999, 1, 4, persisted=True))
    # An old exact-pair ack must not consume the next rollover, either.
    summary = a.begin(7)
    a.complete(8, summary.generation, f("NOTE 5\n"))
    refused(a, lambda: a.acknowledge(999, 1, 4, persisted=True))
    a.acknowledge(9, 2, 5, persisted=True)
    assert [n.generation for n in a.snapshot.notes] == [3, 4, 5]
    assert rollover.oldest.generation == 1  # immutable prior persistence request


def test_absent_persistence_keeps_one_pending_and_slides_raw_window():
    a = attention()
    for n in range(1, 5):
        a.event(n, f("raw\n"))
        a.complete(n, a.begin(n).generation, f(f"NOTE {n}\n"))
    old = a.rollover
    for n in range(5, 501):
        a.event(n, f("raw\n"))
        refused(a, lambda: a.begin(n + 1))
        assert a.rollover == old
        assert len(a.snapshot.recent) <= 24
        assert len(a.state_bytes()) < 10_000
    a.prompt(100_000_000)
    assert not a.snapshot.recent
    assert a.rollover == old  # TTL never expires notes, including oldest/pending
    assert len(a.snapshot.notes) == 3


def test_limits_refuse_atomically():
    a = attention()
    # Rust exact UTF-8/token limit + logical TTL vector, inclusive at boundary.
    a.event(1, Fragment("é" * 256, 512))
    for text, tokens in [("é" * 257, 1), ("x", 513)]:
        refused(a, lambda: a.event(100_000_000, Fragment(text, tokens)))
    assert a.snapshot.now == 1  # even would-be TTL expiration rolled back
    a.prompt(24_000_001)
    assert [e.seq for e in a.snapshot.recent] == [1]
    a.prompt(24_000_002)
    assert not a.snapshot.recent
    a.event(24_000_002, f("incomplete"), completed=False)
    refused(a, lambda: a.begin(24_000_003))
    refused(a, lambda: a.prompt(1))
    refused(a, lambda: a.event(True, f("x")))
    refused(a, lambda: a.event(24_000_003, f("x"), completed=1))
    refused(a, lambda: a.event(24_000_003, "not a fragment"))
    refused(a, lambda: a.complete(24_000_003, True, f("note")))

    b = attention(Limits(note_bytes=4, note_tokens=4))
    b.event(0, f("old"))
    s = b.begin(0)
    refused(b, lambda: b.begin(100))
    refused(b, lambda: b.complete(100, s.generation + 1, f("no")))
    refused(b, lambda: b.complete(100, s.generation, Fragment("ééx", 1)))
    refused(b, lambda: b.complete(100, s.generation, Fragment("x", 5)))
    b.complete(1, s.generation, Fragment("éé", 4))
    assert b.snapshot.notes[0].fragment == Fragment("éé", 4)


@pytest.mark.parametrize("field,maximum", [
    ("recent_us", 3_600_000_000), ("recent_bytes", 32768), ("recent_tokens", 32768),
    ("recent_max", 256), ("notes_max", 32), ("note_bytes", 2048), ("note_tokens", 2048),
])
def test_limit_configuration_boundaries(field, maximum):
    assert getattr(replace(Limits(), **{field: maximum}), field) == maximum
    assert getattr(replace(Limits(), **{field: 1}), field) == 1
    for invalid in [False, True, 0, -1, maximum + 1, 1.0, float("inf"), "1", None]:
        with pytest.raises(AttentionRefused):
            replace(Limits(), **{field: invalid})


@pytest.mark.parametrize("text,tokens", [
    ("", 1), ("x" * 8193, 1), ("é" * 4097, 1), ("\ud800", 1),
    (b"bytes", 1), ("x", True), ("x", False), ("x", 0), ("x", -1),
    ("x", 8193), ("x", 1.0), ("x", float("nan")),
])
def test_fragment_validation(text, tokens):
    with pytest.raises(AttentionRefused):
        Fragment(text, tokens)


def test_exact_fragment_maxima_and_separate_token_charges():
    frag = Fragment("é" * 4096, 8192)
    a = Attention(Limits(recent_bytes=8192, recent_tokens=8192), frag, frag)
    a.event(0, frag)
    assert len(a.prompt(0).text.encode()) == 3 * 8192
    assert a.prompt(0).tokens == 3 * 8192
    b = attention()
    b.event(0, Fragment("é\n", 111))
    assert b.prompt(0).tokens == 127  # supplied charge, not characters/UTF-8 size


def test_completed_prefix_and_independent_capacity_bounds():
    a = attention()
    a.event(0, f("done\n"))
    a.event(0, f("partial\n"), completed=False)
    a.event(0, f("after partial\n"))
    summary = a.begin(0)
    assert (summary.first, summary.through, summary.prompt) == (1, 1, "done\n")
    a.complete(0, summary.generation, f("note\n"))
    assert [e.seq for e in a.snapshot.recent] == [2, 3]
    refused(a, lambda: a.begin(0))
    for limits, frag in [(Limits(recent_max=2), f("x")),
                         (Limits(recent_bytes=4), Fragment("é", 1)),
                         (Limits(recent_tokens=4), Fragment("x", 2))]:
        b = attention(limits)
        for i in range(3):
            b.event(i, frag)
        assert [e.seq for e in b.snapshot.recent] == [2, 3]
    with pytest.raises(FrozenInstanceError):
        a.snapshot.now = 5
    with pytest.raises(FrozenInstanceError):
        summary.generation = 9


def test_clock_range_and_type_atomicity():
    a = attention()
    for bad in [True, False, -1, 1 << 64, 1.5, None, "1"]:
        refused(a, lambda: a.prompt(bad))
    a.event((1 << 64) - 1, f("last"))
    assert a.prompt((1 << 64) - 1).text.endswith("last")


def test_two_hour_replay_bounded_prompts():
    # Same 1Hz / 12-second summary / 3 late arrivals as Rust's two-hour vector.
    # Freeze actual calls, then replay from JSON; no regenerated model answers.
    a = attention()
    trace, expected = [], []

    def call(now, op, **args):
        recorded = {"now": now, "op": op, **args}
        if "fragment" in args:
            recorded["fragment"] = {"text": args["fragment"].text,
                                    "tokens": args["fragment"].tokens}
        trace.append(recorded)
        result = getattr(a, op)(now, **args)
        expected.append((result, a.state_bytes()))
        return result

    for second in range(7200):
        now = second * 1_000_000
        call(now, "event", fragment=f("voice event\n"))
        if second % 12 == 0:
            summary = call(now, "begin")
            for delay in range(1, 4):
                call(now + delay, "event", fragment=f("during note\n"))
            call(now + 4, "complete", generation=summary.generation,
                 fragment=f("I kept the goal.\n"))
            if a.rollover is not None:
                r = a.rollover
                call(now + 5, "acknowledge", oldest_generation=r.oldest.generation,
                     replacement_generation=r.replacement.generation, persisted=True)
        prompt = call(now + 6, "prompt")
        assert prompt.text.startswith("SYSTEM\nPRESENCE\n")
        assert len(prompt.text.encode("utf-8")) <= 16 + 3 * 64 + 512
        assert prompt.tokens <= 16 + 3 * 64 + 512
        assert len(a.state_bytes()) < 10_000
    replay = attention()
    frozen = json.loads(json.dumps(trace, ensure_ascii=False))
    for row, (result, state) in zip(frozen, expected, strict=True):
        op, now = row.pop("op"), row.pop("now")
        if "fragment" in row:
            row["fragment"] = Fragment(**row["fragment"])
        observed = getattr(replay, op)(now, **row)
        assert observed == result
        if op == "prompt":
            assert observed.text.encode("utf-8") == result.text.encode("utf-8")
        assert replay.state_bytes() == state
    assert replay.state_bytes() == a.state_bytes()

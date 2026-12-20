"""Offline acceptance for the caller-owned pre-expiry value API."""
from copy import deepcopy
from dataclasses import FrozenInstanceError
import json

import pytest

from coglet_surface.prefix_compaction import (
    MAX_PREFIX_BYTES, MAX_SUMMARY_BYTES, MAX_SUMMARY_CHARS, Occupancy,
    PrefixBinding, PrefixController, PrefixDecision as D, ProducedSummary,
)


def controller():
    return PrefixController.create('old α\nKEEP\n', len('old α\n'.encode()), 10, 100)


def summary(c, text='digest\n'):
    return ProducedSummary(c.binding, text)


def occupancy(used=89):
    return Occupancy(used, 100)


def test_exact_warm_bytes_expiry_activation_once():
    c = controller()
    job = summary(c)
    c = c.stage(11, job)
    for now in (11, 50, 99):
        result = c.observe(now, occupancy())
        assert result.decision is D.PRESERVED
        assert result.prefix.encode() == b'old \xce\xb1\nKEEP\n'
        c = result.controller
    result = c.observe(100, occupancy())
    assert result.decision is D.ACTIVATED
    assert result.prefix == 'digest\nKEEP\n'
    c = result.controller
    for now, used in ((100, 89), (101, 100)):
        result = c.observe(now, occupancy(used))
        assert result.decision is D.NEEDS_SUMMARY
        assert result.prefix == 'digest\nKEEP\n'
        c = result.controller
    before = c.snapshot()
    with pytest.raises(ValueError, match='binding'):
        c.stage(101, job)
    assert c.snapshot() == before


def test_inclusive_ceiling_before_expiry_and_integer_precision():
    c = controller().stage(10, summary(controller()))
    assert c.observe(10, occupancy()).decision is D.PRESERVED
    assert c.observe(10, occupancy(90)).decision is D.ACTIVATED
    maximum = 2**64 - 1
    c = PrefixController.create('x', 1, 0, maximum, 10000)
    c = c.stage(0, summary(c, 'y'))
    assert c.observe(0, Occupancy(maximum - 1, maximum)).decision is D.PRESERVED
    assert c.observe(0, Occupancy(maximum, maximum)).decision is D.ACTIVATED


@pytest.mark.parametrize('now,used', [(100, 1), (10, 90)])
def test_missing_summary_explicit_and_stage_never_activates(now, used):
    c = controller()
    result = c.observe(now, occupancy(used))
    assert result.decision is D.NEEDS_SUMMARY
    assert result.prefix == c.prefix
    c = result.controller.stage(now, summary(c))
    assert c.prefix == controller().prefix
    assert c.observe(now, occupancy(used)).decision is D.ACTIVATED


def test_wrong_prefix_cut_generation_and_second_job_atomic_refusal():
    c = controller()
    for binding in (PrefixBinding(0, 'old β\nKEEP\n', c.cut_bytes),
                    PrefixBinding(0, c.prefix, 3),
                    PrefixBinding(1, c.prefix, c.cut_bytes)):
        before = c.snapshot()
        with pytest.raises(ValueError, match='binding'):
            c.stage(50, ProducedSummary(binding, 'digest'))
        assert c.snapshot() == before
    # Byte-identical activation must still invalidate the old generation.
    job = summary(c, c.binding.input)
    c = c.stage(10, job)
    before = c.snapshot()
    with pytest.raises(ValueError, match='already staged'):
        c.stage(50, job)
    assert c.snapshot() == before
    c = c.observe(100, occupancy()).controller
    assert c.prefix == controller().prefix
    assert c.generation == 1
    with pytest.raises(ValueError, match='binding'):
        c.stage(100, job)


def test_utf8_byte_cut_and_no_canonical_equivalence():
    c = PrefixController.create('é🙂TAIL', 6, 0, 10)
    assert c.binding.input.encode() == 'é🙂'.encode()
    c = c.stage(0, summary(c, 'α'))
    result = c.observe(10, occupancy())
    assert result.prefix.encode() == 'αTAIL'.encode()
    assert result.controller.cut_bytes == 2
    composed = PrefixController.create('éTAIL', 2, 0, 10)
    decomposed = PrefixController.create('e\u0301TAIL', 3, 0, 10)
    with pytest.raises(ValueError, match='binding'):
        composed.stage(0, summary(decomposed))
    for cut in (0, 1, 3, 4, 5, 11):
        with pytest.raises(ValueError):
            PrefixController.create('é🙂TAIL', cut, 0, 10)


def test_expiry_update_retains_job_and_bytes():
    c = controller().stage(10, summary(controller()))
    c = c.set_expiry(90, 200)
    assert c.staged is not None
    assert c.observe(100, occupancy()).decision is D.PRESERVED
    assert c.observe(200, occupancy()).decision is D.ACTIVATED


def test_regressing_time_and_invalid_occupancy_are_atomic():
    c = controller().stage(20, summary(controller()))
    before = c.snapshot()
    for operation in (lambda: c.observe(19, occupancy(90)),
                      lambda: c.stage(19, summary(c)),
                      lambda: c.set_expiry(19, 500),
                      lambda: c.set_expiry(100, -1),
                      lambda: c.observe(100, None),
                      lambda: c.observe(100, Occupancy(101, 100)),
                      lambda: c.observe(100, Occupancy(0, 0))):
        with pytest.raises(ValueError):
            operation()
        assert c.snapshot() == before
    assert c.observe(20, occupancy(90)).decision is D.ACTIVATED


@pytest.mark.parametrize('bad', [True, -1, 2**64, 1.0, '10', None])
def test_strict_integer_inputs(bad):
    with pytest.raises(ValueError):
        PrefixController.create('x', 1, bad, 100)
    with pytest.raises(ValueError):
        Occupancy(bad, 100)
    with pytest.raises(ValueError):
        controller().observe(bad, occupancy())
    with pytest.raises(ValueError):
        PrefixBinding(bad, 'x', 1)


def test_size_limits_and_surrogate_refusal():
    for text in ('', ' \n', 'x' * (MAX_SUMMARY_CHARS + 1),
                 '🙂' * (MAX_SUMMARY_BYTES // 4 + 1), '\ud800'):
        with pytest.raises(ValueError):
            summary(controller(), text)
    for bps in (0, 10001, True):
        with pytest.raises(ValueError):
            PrefixController.create('x', 1, 0, 1, bps)
    for prefix in ('x' * (MAX_PREFIX_BYTES + 1), '\ud800'):
        with pytest.raises(ValueError):
            PrefixController.create(prefix, 1, 0, 1)
    c = PrefixController.create('x' * MAX_PREFIX_BYTES, 1, 0, 100)
    before = c.snapshot()
    with pytest.raises(ValueError, match='byte limit'):
        c.stage(0, summary(c, 'xx'))
    assert c.snapshot() == before
    c = c.stage(0, summary(c, 'y'))
    assert len(c.observe(100, occupancy()).prefix.encode()) == MAX_PREFIX_BYTES
    # Exact summary boundaries are accepted (chars and encoded bytes separately).
    summary(controller(), 'x' * MAX_SUMMARY_CHARS)
    summary(controller(), '🙂' * (MAX_SUMMARY_BYTES // 4))


def test_restart_before_after_activation_and_replay_equality():
    c = controller().stage(11, summary(controller()))
    replay = c
    old_job = c.staged
    for now, used in ((12, 89), (99, 89), (100, 89), (101, 90), (200, 1)):
        replay = PrefixController.restore(json.loads(json.dumps(replay.snapshot())))
        result = c.observe(now, occupancy(used))
        replay_result = replay.observe(now, occupancy(used))
        assert replay_result == result
        c, replay = result.controller, replay_result.controller
    with pytest.raises(ValueError, match='binding'):
        replay.stage(200, old_job)
    # A new generation can be staged, but not the consumed old job.
    replay = replay.stage(200, summary(replay, 'second\n'))
    assert replay.observe(200, occupancy()).prefix == 'second\nKEEP\n'


def test_corrupt_snapshots_fail_closed():
    c = controller().stage(11, summary(controller()))
    value = c.snapshot()
    replacements = {
        'version': [0, True, 1.0], 'source_prefix': ['different', '\ud800'],
        'source_cut_bytes': [0, 5, 999], 'prefix': ['x' * (MAX_PREFIX_BYTES + 1), 'new α\nKEEP\n'],
        'cut_bytes': [0, 5, 999, True], 'generation': [-1, 2**64, 1],
        'last_ms': [-1, True], 'expires_ms': [-1, None],
        'hard_ceiling_bps': [0, 10001], 'staged': [{}, 'summary'],
    }
    for field, candidates in replacements.items():
        for replacement in candidates:
            invalid = deepcopy(value)
            invalid[field] = replacement
            with pytest.raises(ValueError):
                PrefixController.restore(invalid)
    for field in value:
        invalid = deepcopy(value)
        del invalid[field]
        with pytest.raises(ValueError):
            PrefixController.restore(invalid)
    invalid = deepcopy(value)
    invalid['unknown'] = 1
    with pytest.raises(ValueError):
        PrefixController.restore(invalid)
    for path, replacement in ((('binding', 'cut_bytes'), 3),
                              (('binding', 'generation'), 1),
                              (('binding', 'prefix'), 'other'),
                              (('text',), ''), (('unknown',), 1)):
        invalid = deepcopy(value)
        target = invalid['staged']
        for key in path[:-1]:
            target = target[key]
        target[path[-1]] = replacement
        with pytest.raises(ValueError):
            PrefixController.restore(invalid)
    activated = c.observe(100, occupancy()).controller.snapshot()
    for field, replacement in (('prefix', 'digest\nLOST\n'), ('cut_bytes', 1),
                               ('prefix', ' \nKEEP\n')):
        invalid = deepcopy(activated)
        invalid[field] = replacement
        with pytest.raises(ValueError):
            PrefixController.restore(invalid)
    assert c.snapshot() == value


def test_values_and_snapshot_are_independent_no_default_integration():
    import coglet_surface
    import coglet_surface.planning_prompt as planning
    assert not hasattr(coglet_surface, 'PrefixController')
    c = controller()
    before = c.snapshot()
    staged = c.stage(10, summary(c))
    assert c.snapshot() == before
    with pytest.raises(FrozenInstanceError):
        c.prefix = 'changed'
    snapshot = staged.snapshot()
    snapshot['staged']['binding']['prefix'] = 'changed'
    assert staged.staged.binding.prefix == c.prefix
    # Caller assembly leaves current tail under caller control.
    tail = '\nlatest volatile turn'
    assert staged.observe(99, occupancy()).prefix + tail == c.prefix + tail
    assert staged.observe(100, occupancy()).prefix + tail == 'digest\nKEEP\n' + tail
    prompt = planning.StablePrompt('caller', 'standing', ('read',), {})
    tail_value = planning.PromptTail([], [], [], None)
    original = prompt.build(tail_value)
    staged.observe(100, occupancy())
    assert prompt.build(tail_value) == original

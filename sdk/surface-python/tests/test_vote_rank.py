import asyncio
from dataclasses import FrozenInstanceError

import pytest
from coglet_surface.vote_rank import (
    Ballot,
    EnsembleResult,
    Outcome,
    PeerRanking,
    Voter,
    VoteRank,
)


def callback(value):
    async def answer(request):
        if isinstance(value, Exception):
            raise value
        return value
    return answer


def ensemble(answers, *, ranks=None, **kwargs):
    voters = [Voter(str(i), callback(a), None if ranks is None else callback(ranks[i]))
              for i, a in enumerate(answers)]
    return VoteRank(voters, ['a', 'b'], threshold=800_000,
                    cross_rank=ranks is not None, **kwargs)


def run(engine):
    return asyncio.run(engine.decide('Which value matches the supplied evidence?'))


def test_majority_and_threshold_boundary():
    result = run(ensemble([Ballot('b', 800_000), Ballot('b', 900_000), Ballot('a', 800_000)]))
    assert result == EnsembleResult(Outcome.SELECTED, 'b', 1, (
        Ballot('b', 800_000), Ballot('b', 900_000), Ballot('a', 800_000)))


def test_two_models_need_unanimity():
    assert run(ensemble([Ballot('a', 900_000)] * 2)).winner == 'a'
    assert run(ensemble([Ballot('a', 900_000), Ballot('b', 900_000)])).outcome is Outcome.AMBIGUOUS


def test_abstention_not_a_vote_and_not_a_rank_trigger():
    ranks = [PeerRanking(('a', 'b'), 900_000)] * 2
    result = run(ensemble([Ballot(None, 900_000)] * 2, ranks=ranks))
    assert result.outcome is Outcome.ABSTAINED
    assert result.round == 1
    result = run(ensemble([Ballot(None, 900_000), Ballot('a', 900_000)]))
    assert result.outcome is Outcome.AMBIGUOUS


@pytest.mark.parametrize('bad', [
    {}, None, Ballot('unoffered', 900_000), Ballot(True, 900_000),
    Ballot('a', True), Ballot('a', -1), Ballot('a', 1_000_001),
    Ballot('a', float('nan')), Ballot('\ud800', 900_000),
])
def test_invalid_minority_refuses_majority(bad):
    result = run(ensemble([Ballot('a', 900_000)] * 2 + [bad]))
    assert result.outcome is Outcome.INVALID_ANSWER
    assert result.winner is None


@pytest.mark.parametrize('answer,expected', [
    (RuntimeError('private backend detail'), Outcome.BACKEND_ERROR),
    (Ballot('a', 799_999), Outcome.LOW_CONFIDENCE),
])
def test_failed_or_uncertain_minority_refuses(answer, expected):
    result = run(ensemble([Ballot('a', 900_000)] * 2 + [answer]))
    assert result.outcome is expected
    assert result.winner is None
    assert 'private backend detail' not in repr(result)


def test_invalid_precedes_backend_error_regardless_of_order():
    for answers in ([{}, RuntimeError()], [RuntimeError(), {}]):
        assert run(ensemble(answers)).outcome is Outcome.INVALID_ANSWER


def test_cross_rank_ambiguous_vote_and_peer_exclusion():
    seen = []
    async def rank(request):
        seen.append(request)
        return PeerRanking(('b', 'a'), 800_000)
    voters = [Voter(str(i), callback(Ballot(choice, 900_000)), rank)
              for i, choice in enumerate(('a', 'b', None))]
    result = run(VoteRank(voters, ['a', 'b'], threshold=800_000, cross_rank=True))
    assert (result.outcome, result.winner, result.round) == (Outcome.SELECTED, 'b', 2)
    assert [r.peer_choices for r in seen] == [('b', None), ('a', None), ('a', 'b')]
    assert all(r.candidate_ids == ('a', 'b') for r in seen)


def test_unique_borda_top_without_first_place_majority_refuses():
    orders = [('a', 'b', 'c'), ('b', 'a', 'c'), ('c', 'a', 'b')]
    voters = [Voter(str(i), callback(Ballot(c, 900_000)),
                    callback(PeerRanking(orders[i], 900_000)))
              for i, c in enumerate(('a', 'b', 'c'))]
    result = run(VoteRank(voters, ['a', 'b', 'c'], threshold=800_000, cross_rank=True))
    assert result.round == 2
    assert result.outcome is Outcome.AMBIGUOUS
    assert result.winner is None


def test_rank_timeout_refuses_and_cleans_up():
    cancelled = []
    async def held(request):
        try:
            await asyncio.Event().wait()
        finally:
            cancelled.append(True)
    voters = [Voter('one', callback(Ballot('a', 900_000)), held),
              Voter('two', callback(Ballot('b', 900_000)),
                    callback(PeerRanking(('a', 'b'), 900_000)))]
    result = run(VoteRank(voters, ['a', 'b'], threshold=800_000,
                          cross_rank=True, timeout=0.02))
    assert result.outcome is Outcome.TIMEOUT
    assert result.round == 2
    assert result.rankings[0] is Outcome.TIMEOUT
    assert cancelled == [True]


def test_ranking_tie_abstains():
    result = run(ensemble([Ballot('a', 900_000), Ballot('b', 900_000)],
                          ranks=[PeerRanking(('a', 'b'), 900_000),
                                 PeerRanking(('b', 'a'), 900_000)]))
    assert result.outcome is Outcome.AMBIGUOUS
    assert result.winner is None


@pytest.mark.parametrize('bad,expected', [
    (PeerRanking(('a', 'a'), 900_000), Outcome.INVALID_ANSWER),
    (PeerRanking(('a',), 900_000), Outcome.INVALID_ANSWER),
    (PeerRanking(['a', 'b'], 900_000), Outcome.INVALID_ANSWER),
    (PeerRanking(('a', 'c'), 900_000), Outcome.INVALID_ANSWER),
    (PeerRanking(('a', 'b'), True), Outcome.INVALID_ANSWER),
    (PeerRanking(('a', 'b'), 799_999), Outcome.LOW_CONFIDENCE),
    (RuntimeError(), Outcome.BACKEND_ERROR),
])
def test_rank_whole_round_validation(bad, expected):
    result = run(ensemble([Ballot('a', 900_000), Ballot('b', 900_000)],
                          ranks=[PeerRanking(('a', 'b'), 900_000), bad]))
    assert result.outcome is expected
    assert result.round == 2
    assert result.winner is None


def test_no_ranking_for_majority_or_failed_vote():
    calls = []
    async def rank(request):
        calls.append(request)
        raise AssertionError('must not be called')
    for answers in ([Ballot('a', 900_000)] * 2, [{}, Ballot('a', 900_000)]):
        voters = [Voter(str(i), callback(a), rank) for i, a in enumerate(answers)]
        assert run(VoteRank(voters, ['a', 'b'], threshold=800_000, cross_rank=True)).round == 1
    assert calls == []


def test_fanout_is_concurrent_bounded_and_ordered():
    async def check():
        entered = set()
        cancelled = []
        gate = asyncio.Event()
        async def fast(request):
            entered.add('fast')
            if len(entered) == 2:
                gate.set()
            await gate.wait()
            return Ballot('a', 900_000)
        async def held(request):
            entered.add('held')
            if len(entered) == 2:
                gate.set()
            try:
                await asyncio.Event().wait()
            finally:
                cancelled.append(True)
        engine = VoteRank([Voter('fast', fast), Voter('held', held)], ['a', 'b'],
                          threshold=800_000, timeout=0.05)
        result = await engine.decide('verify')
        assert result.outcome is Outcome.TIMEOUT
        assert result.ballots == (Ballot('a', 900_000), Outcome.TIMEOUT)
        assert cancelled == [True]
    asyncio.run(check())


def test_caller_cancellation_propagates_and_cleans_children():
    async def check():
        entered = 0
        exited = 0
        ready = asyncio.Event()
        async def held(request):
            nonlocal entered, exited
            entered += 1
            if entered == 2:
                ready.set()
            try:
                await asyncio.Event().wait()
            finally:
                exited += 1
        task = asyncio.create_task(VoteRank(
            [Voter('a', held), Voter('b', held)], ['a', 'b'], threshold=0).decide('verify'))
        await ready.wait()
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        assert exited == 2
    asyncio.run(check())


@pytest.mark.parametrize('kwargs', [
    {'voters': []}, {'voters': [Voter('x', callback(None))] * 2},
    {'candidate_ids': ['a', 'a']}, {'candidate_ids': ['a']},
    {'candidate_ids': ['a', '\ud800']}, {'threshold': True}, {'threshold': -1},
    {'timeout': float('inf')}, {'timeout': 0}, {'timeout': 31},
    {'timeout': True}, {'cross_rank': True}, {'cross_rank': 1},
])
def test_invalid_config_before_callbacks(kwargs):
    config = {'voters': [Voter('x', callback(None)), Voter('y', callback(None))],
                  'candidate_ids': ['a', 'b'], 'threshold': 800_000}
    config.update(kwargs)
    with pytest.raises(ValueError):
        VoteRank(**config)


def test_configuration_snapshot_and_question_bounds():
    voters = [Voter('x', callback(Ballot('a', 900_000))),
              Voter('y', callback(Ballot('a', 900_000)))]
    candidates = ['a', 'b']
    engine = VoteRank(voters, candidates, threshold=800_000)
    voters.clear()
    candidates.clear()
    assert run(engine).winner == 'a'
    with pytest.raises(FrozenInstanceError):
        engine.threshold = 0
    for question in ('', '\ud800', 'x' * 16_385):
        with pytest.raises(ValueError):
            asyncio.run(engine.decide(question))

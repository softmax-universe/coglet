"""Run from repo root: PYTHONPATH=sdk/surface-python python3 sdk/surface-python/examples/composite_score.py

Recorded judgments only. The caller owns fallback and any later effect.
"""
from coglet_surface.composite_score import CompositeScore, CompositeScoreComponent
from coglet_surface.decision import Escalation, NoulAnswer, route_noul


def main() -> None:
    composite = CompositeScore([
        CompositeScoreComponent('relevant', weight=3, threshold=800_000),
        CompositeScoreComponent('clear', weight=2, threshold=750_000),
    ])
    recorded = [('clear', NoulAnswer(800_000)), ('relevant', NoulAnswer(900_000))]
    score = composite.score(recorded)
    if isinstance(score, Escalation):
        print('Caller fallback:', score.reason.value)
        return
    decision = route_noul(NoulAnswer(score.millionths), threshold=850_000)
    print('Composed P(true):', score.millionths)
    if isinstance(decision, Escalation):
        print('Caller fallback:', decision.reason.value)
    else:
        print('Caller-owned truth decision:', decision.value)
    # No selected action is executed. Relevance/clarity do not imply permission;
    # independent legality, freshness and effect grants remain the caller's job.


if __name__ == '__main__':
    main()

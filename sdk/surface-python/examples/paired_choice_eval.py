"""Recorded-only example; run with `uv run python examples/paired_choice_eval.py`.

From this SDK directory, pipe stdout to:
(cd ../.. && python3 -B -m tools.offline decision eval -)
One both-correct, one disagreement, one both-wrong => worse accuracy 1/3.
No model, action, scheduling, calibration or position-bias improvement claim.
"""
from coglet_surface import ChoiceAnswer, LegalMenu
from coglet_surface.paired_choice_eval import RecordedChoice, collect_paired_choices


def main():
    # Callers check legality; these opaque objects are never invoked/serialized.
    baseline, escalate = object(), object()
    forward = LegalMenu([('baseline', baseline), ('escalate', escalate)])
    reverse = LegalMenu([('escalate', escalate), ('baseline', baseline)])
    pairs = []
    for case_id, choices in [('both-right', ('baseline', 'baseline')),
                             ('one-wrong', ('baseline', 'escalate')),
                             ('both-wrong', ('escalate', 'escalate'))]:
        # Ties and low confidence retain actual recorded picks, not a fallback.
        answers = [ChoiceAnswer(choice, {'baseline': 500_000, 'escalate': 500_000}, 0)
                   for choice in choices]
        pairs.append((RecordedChoice(case_id, forward, 'baseline', answers[0]),
                      RecordedChoice(case_id, reverse, 'baseline', answers[1])))
    print(collect_paired_choices(pairs), end='')


if __name__ == '__main__':
    main()

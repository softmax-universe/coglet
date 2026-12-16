"""Synthetic caller-owned offline calibration inputs; prints only decision JSONL."""
from coglet_surface.calibration_records import (
    CalibrationChoice, CalibrationScore, collect_calibration_records,
)
from coglet_surface.decision import ChoiceAnswer, LegalMenu
from coglet_surface.score import ScoreAnswer, ScoreScale


if __name__ == '__main__':
    records = [
        CalibrationChoice('choice', 'route.v1', LegalMenu([('a', None), ('b', None)]),
                          ChoiceAnswer('b', {'a': 900_000, 'b': 100_000}, 800_000)),
        CalibrationScore('score', 'route.v1', ScoreScale(['low', 'high']),
                         ScoreAnswer(0, {'low': 100_000, 'high': 900_000}, 850_000)),
    ]
    print(collect_calibration_records(records), end='')

"""Value-only Box acceptance; executable via unittest without pytest discovery."""
import copy
from dataclasses import FrozenInstanceError, replace
from pathlib import Path
import sys
import unittest

# Support the card's repository-root unittest command without installation.
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from coglet_surface.box import (
    MAX_IMAGE_DIMENSION, PIXEL_EDGES_HALF_OPEN, BoxAnswer, BoxSelection,
    Rectangle, route_box,
)
from coglet_surface.decision import Escalation, EscalationReason


class BoxTests(unittest.TestCase):
    def route(self, answer, **kwargs):
        config = dict(width=10, height=8, coordinates=PIXEL_EDGES_HALF_OPEN,
                      threshold=800_000)
        config.update(kwargs)
        return route_box(answer, **config)

    def invalid(self, answer, **kwargs):
        self.assertEqual(self.route(answer, **kwargs),
                         Escalation(EscalationReason.INVALID_ANSWER))

    def test_valid_edges_including_full_image_and_single_pixel(self):
        for box in [Rectangle(0, 0, 10, 8), Rectangle(9, 7, 10, 8),
                    Rectangle(0, 0, 1, 1), Rectangle(2, 3, 7, 6)]:
            with self.subTest(box=box):
                answer = BoxAnswer(box, 800_000)
                result = self.route(answer)
                self.assertEqual(result, BoxSelection(box, 800_000))
                self.assertIsNot(result.rectangle, box)
                with self.assertRaises(FrozenInstanceError):
                    result.rectangle.left = 1

    def test_invalid_edges_table(self):
        boxes = [Rectangle(-1, 0, 1, 1), Rectangle(0, -1, 1, 1),
                 Rectangle(0, 0, 11, 1), Rectangle(0, 0, 1, 9),
                 Rectangle(1, 0, 1, 1), Rectangle(0, 1, 1, 1),
                 Rectangle(2, 0, 1, 1), Rectangle(0, 2, 1, 1),
                 Rectangle(0, 0, 1 << 100, 1), Rectangle(-(1 << 100), 0, 1, 1)]
        for box in boxes:
            with self.subTest(box=box):
                self.invalid(BoxAnswer(box, 1_000_000))
                self.invalid(BoxAnswer(box, 0))  # validation before confidence

    def test_each_edge_requires_exact_int(self):
        for field in ['left', 'top', 'right', 'bottom']:
            for value in [True, False, 0.0, 1.0, 0.5, float('nan'),
                          float('inf'), float('-inf'), '1', None, [], {}]:
                with self.subTest(field=field, value=value):
                    box = replace(Rectangle(0, 0, 2, 2), **{field: value})
                    self.invalid(BoxAnswer(box, 1_000_000))

    def test_invalid_dimensions_and_coordinate_configuration(self):
        for dimension in ['width', 'height']:
            for value in [0, -1, MAX_IMAGE_DIMENSION + 1, 1 << 100,
                          True, False, 1.0, float('nan'), float('inf'), None, '10']:
                with self.subTest(dimension=dimension, value=value):
                    with self.assertRaises(ValueError):
                        self.route(None, **{dimension: value})
        for coordinates in [None, '', 'pixels', 'normalized', 'xywh',
                            'pixel_edges_inclusive', True, 1, []]:
            with self.subTest(coordinates=coordinates):
                with self.assertRaises(ValueError):
                    self.route(None, coordinates=coordinates)
        with self.assertRaises(TypeError):
            route_box(None, width=1, height=1, threshold=0)  # no unit default

    def test_maximum_dimensions_no_overflow(self):
        size = MAX_IMAGE_DIMENSION
        box = Rectangle(0, 0, size, size)
        self.assertEqual(self.route(BoxAnswer(box, 1_000_000), width=size,
                                    height=size), BoxSelection(box, 1_000_000))
        self.assertLess(size * size, 1 << 63)
        self.invalid(BoxAnswer(Rectangle(0, 0, size + 1, size), 1_000_000),
                     width=size, height=size)
        self.assertEqual(self.route(BoxAnswer(Rectangle(0, 0, 1, 1), 800_000),
                                    width=1, height=1),
                         BoxSelection(Rectangle(0, 0, 1, 1), 800_000))

    def test_probability_and_threshold_validation(self):
        for value in [-1, 1_000_001, 1 << 100, True, False, 0.0, 1.0,
                      float('nan'), float('inf'), float('-inf'), None, '800000', []]:
            with self.subTest(value=value):
                with self.assertRaises(ValueError):
                    self.route(None, threshold=value)
                self.invalid(BoxAnswer(Rectangle(0, 0, 1, 1), value), threshold=0)
        for confidence, threshold, selected in [
                (799_999, 800_000, False), (800_000, 800_000, True),
                (800_001, 800_000, True), (0, 0, True),
                (999_999, 1_000_000, False), (1_000_000, 1_000_000, True)]:
            with self.subTest(confidence=confidence, threshold=threshold):
                result = self.route(BoxAnswer(Rectangle(0, 0, 1, 1), confidence),
                                    threshold=threshold)
                self.assertEqual(isinstance(result, BoxSelection), selected)
                if not selected:
                    self.assertEqual(result, Escalation(EscalationReason.LOW_CONFIDENCE))

    def test_missing_malformed_and_backend_answers(self):
        for answer in [None, False, {}, {'box': [0, 0, 1, 1], 'confidence': 900_000},
                       Rectangle(0, 0, 1, 1), BoxAnswer(None, 900_000),
                       BoxAnswer([0, 0, 1, 1], 900_000),
                       BoxAnswer({'left': 0, 'top': 0, 'right': 1, 'bottom': 1}, 900_000)]:
            with self.subTest(answer=answer):
                self.invalid(answer)
        self.assertEqual(self.route(RuntimeError('unavailable')),
                         Escalation(EscalationReason.BACKEND_ERROR))
        partial = object.__new__(BoxAnswer)
        self.invalid(partial)
        partial_box = object.__new__(Rectangle)
        self.invalid(BoxAnswer(partial_box, 900_000))

    def test_bindings_optional_but_exact_when_supplied(self):
        answer = BoxAnswer(Rectangle(0, 0, 1, 1), 900_000, 'target', 'frame-1')
        for config in [{}, {'question_id': 'target'}, {'request_id': 'frame-1'},
                       {'question_id': 'target', 'request_id': 'frame-1'}]:
            self.assertIsInstance(self.route(answer, **config), BoxSelection)
        for field, wrong in [('question_id', 'other'), ('request_id', 'frame-2')]:
            self.invalid(answer, **{field: wrong})
            self.invalid(replace(answer, **{field: None}), **{field: getattr(answer, field)})
        for field in ['question_id', 'request_id']:
            for value in ['', True, 12, [], '\ud800', 'é' * 513]:
                with self.subTest(field=field, value=value):
                    with self.assertRaises(ValueError):
                        self.route(answer, **{field: value})
                    self.invalid(replace(answer, **{field: value}))
            label = 'é' * 512
            self.assertIsInstance(self.route(replace(answer, **{field: label}),
                                              **{field: label}), BoxSelection)

    def test_exhaustive_small_geometry_property_and_unchanged_replay(self):
        for width, height in [(1, 1), (2, 3), (3, 2)]:
            for left in range(-1, width + 2):
                for right in range(-1, width + 2):
                    for top in range(-1, height + 2):
                        for bottom in range(-1, height + 2):
                            box = Rectangle(left, top, right, bottom)
                            answer = BoxAnswer(box, 800_000, 'q', 'r')
                            before = copy.deepcopy(answer)
                            config = dict(width=width, height=height,
                                          question_id='q', request_id='r')
                            result = self.route(answer, **config)
                            expected = (0 <= left < right <= width and
                                        0 <= top < bottom <= height)
                            self.assertEqual(isinstance(result, BoxSelection), expected)
                            self.assertEqual(result, self.route(answer, **config))
                            self.assertEqual(answer, before)
                            if expected:
                                self.assertEqual(result.rectangle, box)
                                self.assertGreater((right-left) * (bottom-top), 0)

    def test_no_callbacks_coercion_or_custom_record_methods(self):
        class ActiveInt(int):
            def __lt__(self, other):
                raise AssertionError('must not compare subclass')

        class ActiveRectangle(Rectangle):
            def __getattribute__(self, name):
                raise AssertionError('must not inspect subclass')

        class ActiveAnswer(BoxAnswer):
            def __getattribute__(self, name):
                raise AssertionError('must not inspect subclass')

        def callback():
            raise AssertionError('must not call')

        for answer in [callback, ActiveAnswer(None, 0),
                       BoxAnswer(ActiveRectangle(0, 0, 1, 1), 900_000),
                       BoxAnswer(Rectangle(ActiveInt(0), 0, 1, 1), 900_000)]:
            self.invalid(answer)

    def test_usage_example(self):
        text = (Path(__file__).parents[1] / 'BOX.md').read_text()
        example = text.split('```python\n', 1)[1].split('```', 1)[0]
        exec(compile(example, 'BOX.md example', 'exec'), {})


if __name__ == '__main__':
    unittest.main()

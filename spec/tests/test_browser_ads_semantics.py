"""Pure contract vectors for request/result correlation and page-change undo.

An independent executor must pass these obligations over real DOM fixtures too.
This oracle neither discovers ads nor qualifies an implementation's permissions.
"""
from copy import deepcopy
import unittest


def check_reports(steps, completed, stop, reports):
    expected = [] if stop == 'navigated' else [
        i for i, step in enumerate(steps[:completed]) if step == {'kind': 'hide', 'report': True}]
    if [r['step'] for r in reports] != expected:
        raise ValueError('report correlation')
    for r in reports:
        count = r['count']
        if len(r['locations']) != min(count, 32) or r['truncated'] != (count > 32):
            raise ValueError('report count')
        for b in r['locations']:
            if b['x_milli'] + b['width_milli'] > 10000 or b['y_milli'] + b['height_milli'] > 10000:
                raise ValueError('viewport bounds')


class BrowserAdsSemanticsTests(unittest.TestCase):
    def setUp(self):
        self.steps = [{'kind': 'hide', 'report': True}, {'kind': 'hide', 'report': True}]
        self.zero = dict(step=0, count=0, locations=[], truncated=False)
        self.box = dict(x_milli=0, y_milli=0, width_milli=100, height_milli=100)

    def test_zero_and_partial_failure_and_navigation(self):
        check_reports(self.steps, 1, 'done', [self.zero])
        check_reports(self.steps, 1, 'error', [self.zero])
        check_reports(self.steps, 1, 'navigated', [])
        for completed, stop, reports in [(0, 'error', [self.zero]), (1, 'done', []),
                                         (1, 'navigated', [self.zero])]:
            with self.assertRaises(ValueError):
                check_reports(self.steps, completed, stop, reports)

    def test_location_count_order_and_privacy_boundaries(self):
        report = dict(step=0, count=256, locations=[self.box] * 32, truncated=True)
        check_reports(self.steps, 1, 'done', [report])
        second = dict(self.zero, step=1)
        check_reports(self.steps, 2, 'done', [report, second])
        for bad in [dict(report, truncated=False), dict(report, count=31),
                    dict(report, locations=[]), dict(self.zero, truncated=True),
                    dict(report, locations=[dict(self.box, x_milli=9999)] * 32)]:
            with self.assertRaises(ValueError):
                check_reports(self.steps, 1, 'done', [bad])
        for reports in [[second, report], [report, report]]:
            with self.assertRaises(ValueError):
                check_reports(self.steps, 2, 'done', reports)

    def test_one_nonzero_hide_is_one_undo_unit_zero_is_none(self):
        # Model only the specified stack effect; no browser implementation here.
        for hidden in ([], ['ad1'], ['ad1', 'ad2'], [f'ad{i}' for i in range(256)]):
            with self.subTest(count=len(hidden)):
                page = {'earlier': 'edited', **{box: 'visible' for box in hidden}}
                before = deepcopy(page)
                stack = [{'earlier': 'original'}]
                if hidden:
                    stack.append({box: page[box] for box in hidden})
                    page.update({box: 'hidden' for box in hidden})
                self.assertEqual(len(stack), 1 + bool(hidden))
                if hidden:
                    page.update(stack.pop())  # browser.edit undo steps:1
                    self.assertEqual(page, before)
                    self.assertEqual(stack, [{'earlier': 'original'}])
                else:
                    self.assertEqual(page, before)
                    self.assertEqual(stack, [{'earlier': 'original'}])


if __name__ == '__main__':
    unittest.main()

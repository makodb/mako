"""A malformed preference is the only difference after the baseline read."""

from collections import Counter
import unittest

from mongo80 import preference_tags as model
from mongo80.terms import Unsupported, Violation, check


class PreferenceTags(unittest.TestCase):
    def test_controls(self):
        cases = list(model.histories())
        self.assertEqual(len(cases), 64)
        self.assertEqual(len({p.name for p in cases}), 64)
        counts = Counter()
        for p in cases:
            seed, before, after = p.steps
            self.assertEqual(seed.command, "insert")
            self.assertEqual(before.command, after.command)
            a, b = dict(before.request), dict(after.request)
            self.assertNotEqual(a.pop("$readPreference"), b.pop("$readPreference"))
            self.assertEqual(a, b)
            if after.review is not None:
                counts[after.review.rule] += 1
                if after.review.rule == model.ABSENT:
                    self.assertEqual(before.expect, after.expect)
                else:
                    self.assertEqual(before.expect, after.review.expect)
        self.assertEqual(counts, {model.ABSENT: 2, model.UNFILTERED: 8, model.ARRAY: 12})

    def test_filter(self):
        step = model.trial("nearest", "badTail", "count").steps[-1]
        self.assertEqual(step.request["$readPreference"]["tags"], [{}, "extra"])
        check(step.expect, {"ok": 0, "code": 14, "errmsg": "type"}, {})
        check(step.review.expect, {"ok": 1, "n": 2}, {})
        with self.assertRaises(Violation):
            check(step.review.expect, {"ok": 1, "n": 3}, {})
        with self.assertRaises(Violation):
            check(step.expect, {"ok": 1, "n": 2}, {})

    def test_topology(self):
        for mode, case in (("secondary", "empty"), ("primary", "fallback"), ("nearest", "specific")):
            with self.assertRaises(Unsupported):
                model.document(mode, case)

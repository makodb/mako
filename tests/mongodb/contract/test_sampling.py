from itertools import combinations, permutations
import unittest

import contract
from mongo80.aggregation import pipeline
from mongo80.expressions import ExpressionFailure
from mongo80.sampling_cases import draw, even, population, rate
from mongo80.terms import Long, Sample, Unsupported, Violation, check


class SamplingTests(unittest.TestCase):
    def test_every_permutation_of_a_legal_draw(self):
        expected = pipeline(population(), [even(), draw(3)], set())
        eligible = population()[::2]
        for selection in permutations(eligible, 3):
            check(expected, list(selection), {})
        a, b, c, d = eligible[:4]
        for wrong in ([a, b], [a, b, c, d], [a, b, b], [a, b, population()[1]],
                      [a, b, {**c, "data": []}], [a, b, {**c, "_id": Long(c["_id"])}],
                      [a, b, None], [a, b, {}]):
            with self.assertRaises(Violation):
                check(expected, wrong, {})

    def test_every_subset_can_be_selected_at_an_interior_rate(self):
        rows = population()[:4]
        for p in (0.0, 0.3, 1.0):
            pattern = pipeline(rows, [rate(p)], set())
            for n in range(len(rows) + 1):
                for selection in combinations(rows, n):
                    if p == 0.0 and n or p == 1.0 and n != len(rows):
                        with self.assertRaises(Violation):
                            check(pattern, list(selection), {})
                    else:
                        check(pattern, list(selection), {})
            with self.assertRaises(Violation):
                check(pattern, [rows[1]] * len(rows), {})

    def test_ambiguous_and_malformed_domains_are_distinct(self):
        history = next(p for p in contract.compile_plans("sampling") if p.name == "aggregate-random_size_zero")
        self.assertEqual(history.steps[1].review.rule, "sample.zero")
        for stage in (draw(-1), draw(1.5), rate(2.5), rate(-0.125)):
            with self.assertRaises(ExpressionFailure):
                pipeline(population(), [stage], set())
        for stages in ([draw(1), even()], [rate(0.5), draw(1)]):
            with self.assertRaises(Unsupported):
                pipeline(population(), stages, set())
        with self.assertRaises(Unsupported):
            Sample(population() * 2, 1)

    def test_consecutive_draws_cannot_add_rows_or_return_the_same_id_twice(self):
        eligible = population()[::2]
        check(pipeline(population(), [draw(0)], set()), [], {})
        check(pipeline(population(), [even(), draw(Long(6))], set()), eligible[::-1], {})
        draw_two = pipeline(population(), [even(), draw(3), draw(2), draw(8)], set())
        check(draw_two, eligible[-2:], {})
        for wrong in (eligible[:1], eligible[:3], [eligible[0]] * 2, population()[:2],
                      [eligible[0], {**eligible[1], "group": 8}]):
            with self.assertRaises(Violation):
                check(draw_two, wrong, {})

    def test_malformed_sample_codes_are_distinct(self):
        for arg, expected in (("bad", 28745), ({"size": "n"}, 28746), ({"size": -1.0}, 28747),
                              ({"size": 1, "extra": 2}, 28748), ({}, 28749)):
            with self.assertRaises(ExpressionFailure) as caught:
                pipeline(population(), [{"$sample": arg}], set())
            self.assertEqual(caught.exception.code, expected)

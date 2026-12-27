import unittest
from collections import Counter

from mongo80 import arithmetic_plans, place_cases, round_types as r, stable_client
from mongo80.decimal128 import parse
from mongo80.terms import Kind, Violation, check


def batch(term):
    if "rows" in term.fields:
        return term.fields["rows"]
    reply = term.fields.get("reply", term)
    return reply.fields["cursor"].fields["firstBatch"]


class DirectedTypes(unittest.TestCase):
    def test_type_and_value_are_distinct_requirements(self):
        totals = Counter()
        for plans in (arithmetic_plans.histories(), place_cases.histories(),
                      stable_client.ordinary(arithmetic_plans.clients()), stable_client.ordinary(place_cases.clients())):
            for plan in plans:
                seed = plan.steps[0].request
                source = {row["_id"]: row for row in seed.get("command", seed)["documents"]}
                for step in plan.steps:
                    review = getattr(step, "review", None)
                    if not review or review.rule not in (r.DIRECTED_TYPE, r.DIRECTED_C_TYPE):
                        continue
                    primary, = batch(step.expect)
                    alternate, = batch(review.expect)
                    key, = primary.keys() - {"_id"}
                    self.assertEqual(primary["_id"], alternate["_id"])
                    is_double = type(source[primary["_id"]]["v"]) is float
                    self.assertIs(alternate[key], Kind.DOUBLE if is_double else Kind.DECIMAL128)
                    totals[review.rule, is_double] += 1
                    check(alternate, primary, {})
                    wrong = {**primary, key: 77.5 if is_double else parse("77.5")}
                    check(alternate, wrong, {})
                    with self.assertRaises(Violation):
                        check(primary, wrong, {})
                    for bad in (parse("77.5") if is_double else 77.5, 0, None, "NaN"):
                        with self.assertRaises(Violation):
                            check(alternate, {**primary, key: bad}, {})
        self.assertEqual(totals, {(r.DIRECTED_TYPE, True): 60, (r.DIRECTED_TYPE, False): 64,
                                  (r.DIRECTED_C_TYPE, True): 10, (r.DIRECTED_C_TYPE, False): 14})

    def test_tag_accepts_nonfinite_values_only_in_its_own_format(self):
        for spelling in ("Infinity", "-Infinity", "NaN"):
            number, decimal = float(spelling), parse(spelling)
            self.assertTrue(Kind.DOUBLE.accepts(number))
            self.assertTrue(Kind.DECIMAL128.accepts(decimal))
            self.assertFalse(Kind.DOUBLE.accepts(decimal))
            self.assertFalse(Kind.DECIMAL128.accepts(number))

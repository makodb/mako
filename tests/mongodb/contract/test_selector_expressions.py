import unittest

from mongo80 import expressions, find_expressions, selector_expressions as p
from mongo80.terms import Bag, Kind, Number, Violation, check


def batch(step, driver):
    if driver:
        return step.expect.fields["rows"]
    return step.expect.fields["cursor"].fields["firstBatch"]


class ComputedSelectors(unittest.TestCase):
    def test_whole_expression_reaches_both_writes(self):
        examples = list(find_expressions.examples())
        self.assertEqual(len(examples), 151)
        for driver, plans in ((False, p.histories()), (True, p.clients())):
            for (symbol, (_, fields)), plan in zip(examples, plans, strict=True):
                self.assertTrue(plan.name.endswith(symbol[1:]))
                seed, yes, no, update, after, delete, last = plan.steps
                rows = seed.request["documents"]
                positive = yes.request["filter"]
                self.assertEqual(positive["$expr"]["$let"]["vars"]["computed"], next(iter(fields.values())))
                negative = {"$expr": {"$not": [positive["$expr"]]}}
                self.assertEqual(no.request["filter"], negative)
                self.assertEqual(batch(yes, driver), rows[::2])
                self.assertEqual(batch(no, driver), rows[1:2])
                updated = [dict(rows[0], changed=True), rows[1], dict(rows[2], changed=True)]
                self.assertEqual(batch(after, driver), updated)
                self.assertEqual(batch(last, driver), updated[::2])
                if driver:
                    for call, api, query in ((update, "update_many", positive), (delete, "delete_many", negative)):
                        self.assertEqual(call.request["api"], "mongoc_collection_" + api)
                        self.assertEqual(call.request["filter"], query)
                        event, = call.expect.fields["events"]
                        statement, = event["command"].fields[call.command + "s"]
                        self.assertEqual((statement if isinstance(statement, dict) else statement.fields)["q"], query)
                    self.assertEqual(update.expect.fields["reply"].fields["modifiedCount"], 2)
                    self.assertEqual(delete.expect.fields["reply"].fields["deletedCount"], 1)
                else:
                    self.assertEqual(update.request["updates"][0]["q"], positive)
                    self.assertEqual(delete.request["deletes"][0], {"q": negative, "limit": 0})
                    self.assertEqual(update.expect.fields["nModified"], Number(2, True))
                    self.assertEqual(delete.expect.fields["n"], Number(1, True))

    def test_row_identity_matters_even_when_counts_match(self):
        for driver, plans in ((False, p.histories()), (True, p.clients())):
            plan = next(h for h in plans if h.name.endswith("_toString"))
            seed, yes, no, _, after, _, last = plan.steps
            a, b, c = seed.request["documents"]
            self.assertEqual([r["reference"] for r in (a, b, c)], ["1", None, "3"])
            for step, wrong in ((yes, [a, b]), (no, [c]), (after, [a, dict(b, changed=True), dict(c, changed=True)]),
                                (last, [dict(a, changed=True), b])):
                with self.assertRaises(Violation):
                    check(batch(step, driver), wrong, {})

    def test_order_independent_without_duplicate_or_range_leakage(self):
        def accepts(value, candidate, positive=True):
            body, reference, _ = p.criterion(value, positive)
            return expressions.value(body, {"reference": reference}, set(), {"computed": candidate})

        for result in ([2, 1], [1, 2]):
            self.assertTrue(accepts(Bag([1, 2]), result))
            self.assertFalse(accepts(Bag([1, 2]), result, False))
        for result in ([1, 1, 2], [2, 2], [2, 3], []):
            self.assertFalse(accepts(Bag([1, 2]), result))
        for sample in (0.0, 0.5, 1.0):
            self.assertTrue(accepts(Kind.UNIT_DOUBLE, sample))
            self.assertFalse(accepts(Kind.UNIT_DOUBLE, sample, False))
        for sample in (-0.01, 1.01, 0, 1):
            self.assertFalse(accepts(Kind.UNIT_DOUBLE, sample))

from dataclasses import replace
import unittest

from mongo80 import numeric, remainder_cases as r, stable_client
from mongo80.decimal128 import parse
from mongo80.expressions import ExpressionFailure
from mongo80.terms import DecimalResult, Long, Violation, check, same_pattern
import run


class RemainderExpressions(unittest.TestCase):
    def test_fixture_databases_are_disjoint_and_readback_has_the_right_namespace(self):
        seen = set()
        for raw, client in zip(r.histories(), r.clients()):
            db = raw.steps[0].request["$db"]
            other = client.steps[0].request["database"]
            self.assertEqual({s.request["$db"] for s in raw.steps}, {db})
            self.assertEqual({s.request["database"] for s in client.steps}, {other})
            for name in (db, other):
                self.assertNotIn(name, seen)
                seen.add(name)
            read = client.steps[-1]
            cursor = read.expect.fields["reply"].fields["cursor"].fields
            self.assertEqual(cursor["ns"], other + "." + read.request["command"]["find"])
            self.assertTrue(same_pattern(cursor["firstBatch"], raw.steps[0].request["documents"]))

    def test_wider_operand_and_nonfinite_classes(self):
        h = r.plan("special")
        inputs = h.steps[0].request["documents"]
        self.assertEqual(len(inputs), 57)
        output = h.steps[1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(len(inputs), len(output))
        for row, item in zip(inputs, output):
            v, p = row["v"], row["p"]
            self.assertEqual(row["_id"], item["_id"])
            rule = item["remainder"]
            self.assertIs(type(rule), DecimalResult)
            if v in r.FINITE and p in (*r.DECIMAL[:2], *r.DOUBLE[:2]):
                answer = parse(str(v)) if type(v) in (float, Long, int) else v
            else:
                answer = parse("NaN")
            check(rule, answer, {})
            with self.assertRaises(Violation):
                check(rule, float("nan"), {})
        self.assertEqual(numeric.remainder(Long(2**53 + 1), parse("Infinity")), parse("9007199254740993"))

    def test_short_circuit_and_null_precedence(self):
        h = r.plan("skipped")
        documents = h.steps[0].request["documents"]
        rows = h.steps[1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(len(documents), 24)
        self.assertEqual(len(rows), len(documents))
        for doc, row in zip(documents, rows):
            v = doc["v"]
            self.assertTrue(same_pattern(row, {"_id": doc["_id"], "first": v, "yes": v, "no": v,
                                               "branch": v, "absent": None, "empty": None}))
            with self.assertRaises(ExpressionFailure):
                numeric.remainder(v, doc["p"])

    def test_selected_remainder_reports_its_own_code(self):
        calls = r.monitored("chosen").steps[1:-1]
        self.assertEqual(len(calls), 3)
        names = set()
        for call in calls:
            fields = call.expect.fields
            code = fields["reply"].fields["code"]
            self.assertEqual(fields["error"].fields["code"].name, code.name)
            names.add(code.name)
            for value in (16610, 4848403):
                check(code, value, {})
            with self.assertRaises(Violation):
                check(code, 14, {})
        self.assertEqual(len(names), 3)

    def test_continuation_is_bound_to_the_complete_request(self):
        for plan in (*r.histories(), *stable_client.ordinary(r.clients())):
            self.assertFalse(run.independent_tail(plan, 1))
            for i in range(2, len(plan.steps)):
                self.assertTrue(run.independent_tail(plan, i))
            self.assertFalse(run.independent_tail(plan, len(plan.steps)))
            other = replace(plan, steps=plan.steps[:-1] + (plan.steps[0],))
            self.assertFalse(run.independent_tail(other, 2))

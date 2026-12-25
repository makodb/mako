"""The computed field must retain the BSON type of the wider operand."""

import math
import unittest

from mongo80 import find_remainders as cases, stable_client
from mongo80.terms import Long, Violation, check


def rows(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class FindRemainder(unittest.TestCase):
    def test_all_pairs_have_exact_types_and_preserve_the_input(self):
        insert, query, end = cases.plan("finite").steps
        expected = (0.5, 0.5, 0.5, 1.5, 2.0, 2, Long(2), 1.5, 2.0, Long(2), Long(2),
                    50_000_000_000.0, Long(200_000_000_000))
        result = rows(query)
        batch = [{"key": i, "value": n} for i, n in enumerate(expected)]
        check(result, batch, {})
        self.assertEqual(query.request["projection"]["_id"], 0)
        self.assertIn("expr.mod", query.rules)
        self.assertIn("project.value", query.rules)
        self.assertIn(cases.VALUE, query.rules)
        check(rows(end), insert.request["documents"], {})
        for i, n in ((4, 2), (5, Long(2)), (6, 2), (11, Long(50_000_000_000))):
            changed = [*batch]
            changed[i] = {**batch[i], "value": n}
            with self.assertRaises(Violation):
                check(result, changed, {})

    def test_nonfinite_operands_in_both_positions(self):
        _, *queries, end = cases.plan("special").steps
        a, b, c, d, e, f = [rows(s)[0]["value"] for s in queries]
        self.assertTrue(all(type(v) is float and math.isnan(v) for v in (a, b, c, d)))
        for v in (e, f):
            self.assertIs(type(v), float)
            self.assertEqual(v, 10.0)
        self.assertEqual(rows(end), [{"_id": 1, "v": 10.0}])

    def test_zero_divisors_and_client_reply_must_agree(self):
        plan = cases.plan("zero")
        clients = list(stable_client.ordinary(cases.clients()))
        client = clients[-1]
        self.assertNotEqual(client.steps[0].request["database"], plan.steps[0].request["$db"])
        self.assertEqual(len(client.steps), 5)
        for wire, call, kind in zip(plan.steps[1:-1], client.steps[1:-1], (float, int, Long), strict=True):
            self.assertIs(type(wire.request["projection"]["value"]["$mod"][1]), kind)
            self.assertIn(cases.ZERO, wire.rules)
            self.assertNotIn("modulus.zero", wire.rules)
            event = {"name": "find", "database": call.request["database"], "command": call.request["command"]}
            for code in (16610, 4848403):
                reply = {"ok": 0, "code": code, "errmsg": "zero"}
                check(wire.expect, reply, {})
                error = {"domain": "server", "code": code, "message": "zero"}
                actual = {"success": False, "reply": reply, "error": error, "events": [event]}
                check(call.expect, actual, {})
                other = 4848403 if code == 16610 else 16610
                for change in ({"events": []}, {"error": {**error, "code": other}}, {"success": True}):
                    with self.assertRaises(Violation):
                        check(call.expect, {**actual, **change}, {})
            with self.assertRaises(Violation):
                check(wire.expect, {"ok": 0, "code": 14, "errmsg": "type"}, {})

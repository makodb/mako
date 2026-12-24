from dataclasses import replace
import unittest

from mongo80 import arithmetic_plans as a, stable_client
from mongo80.decimal128 import parse
from mongo80.terms import Long, Violation, check
import run


class ArithmeticPlans(unittest.TestCase):
    def test_each_expression_is_planned_intact(self):
        for plan in a.histories():
            group = plan.name.endswith("_group")
            insert, change, confirm, *pairs, readback = plan.steps
            self.assertEqual((insert.command, readback.command), ("insert", "find"))
            engine = change.request[a.MODE]
            self.assertEqual(confirm.expect.fields[a.MODE], engine)
            classic = {"stage": "PROJECTION_DEFAULT"}
            slot = {"queryPlan": classic, "slotBasedPlan": {"stages": "project"}}
            winners = [classic, slot] if engine == a.ENGINES[0] else [slot, classic]
            for explain, query in zip(pairs[::2], pairs[1::2], strict=True):
                db = explain.request["$db"]
                self.assertEqual({**explain.request["explain"], "$db": db}, query.request)
                if group and engine == a.ENGINES[0]:
                    check(explain.expect, {"ok": 1., "stages": [{"$group": {"_id": "$_id"}}]}, {})
                    with self.assertRaises(Violation):
                        check(explain.expect, {"ok": 1., "stages": [{"$project": {}}]}, {})
                    continue
                planner = explain.expect.fields["queryPlanner"]
                if group:
                    with self.assertRaises(Violation):
                        check(planner, {"optimizedPipeline": True, "winningPlan": slot}, {})
                    winners[0] = {**slot, "queryPlan": {"stage": "GROUP"}}
                check(planner, {"optimizedPipeline": True, "winningPlan": winners[0]}, {})
                for plan_doc in ({"optimizedPipeline": True, "winningPlan": winners[1]},
                                 {"optimizedPipeline": False, "winningPlan": winners[0]},
                                 {"optimizedPipeline": True, "winningPlan": {**classic, **slot,
                                                                          "slotBasedPlan": {"stages": ""}}}):
                    with self.assertRaises(Violation):
                        check(planner, plan_doc, {})

    def test_key_stage_and_alternate_shapes(self):
        from mongo80.terms import same_pattern
        for family in a.FAMILIES:
            key = a.controlled(family, a.ENGINES[1])
            scan = a.controlled(family, a.ENGINES[1], "scan")
            group = a.controlled(family, a.ENGINES[1], "group")
            for i, step in enumerate(key.steps[3:-1:2]):
                def reply(stage):
                    return {"ok": 1., "queryPlanner": {"optimizedPipeline": True, "winningPlan": stage}}
                lookup = {"stage": "PROJECTION_DEFAULT", "inputStage": {"stage": "IDHACK"}}
                self.assertEqual(step.review.rule, "arithmetic.keyed")
                check(step.review.expect, reply(lookup), {})
                for bad in ({"stage": "COLLSCAN"}, {**lookup, "slotBasedPlan": {}}):
                    with self.assertRaises(Violation):
                        check(step.review.expect, reply(bad), {})
                with self.assertRaises(Violation):
                    check(step.expect, reply(lookup), {})
                expected = key.steps[4 + i * 2]
                for h in (scan, group):
                    self.assertIsNone(h.steps[3 + i * 2].review)
                    q = h.steps[4 + i * 2]
                    self.assertEqual(q.request["pipeline"][0]["$match"].keys(), {"selector"})
                    self.assertEqual(q.request["pipeline"][1], expected.request["pipeline"][1])
                    if "modulus.zero" in expected.rules:
                        self.assertTrue(same_pattern(expected.expect, q.expect))
                    else:
                        for p in (q, expected):
                            self.assertEqual(len(p.expect.fields["cursor"].fields["firstBatch"]), 1)
                        self.assertTrue(same_pattern(q.expect.fields["cursor"].fields["firstBatch"],
                                                     expected.expect.fields["cursor"].fields["firstBatch"]))

    def test_overflow_in_both_directions(self):
        plan = a.plain("round", "test")
        for i, rounded, cut in ((0, Long(2147483650), 2147483640),
                                (1, Long(-2147483650), -2147483640),
                                (2, Long(-2147483650), Long(-2147483640)),
                                (4, -2147483600, -2147483600),
                                (22, 2147483640, 2147483640),
                                (25, -2147483640, -2147483640)):
            row, = plan.steps[i + 1].expect.fields["cursor"].fields["firstBatch"]
            expected = {"_id": i, "rounded": rounded, "cut": cut}
            check(row, expected, {})
            with self.assertRaises(Violation):
                check(row, {**expected, "rounded": float(rounded)}, {})

    def test_sign_and_type_of_infinite_decimal(self):
        plan = a.plain("directed", "test")
        for row_id in (4, 6):
            for i, op in enumerate(("ceiling", "floor")):
                result, = plan.steps[1 + row_id * 2 + i].expect.fields["cursor"].fields["firstBatch"]
                sign = "" if row_id == 4 else "-"
                check(result[op], parse(sign + "Infinity"), {})
                for wrong in (parse("NaN"), float(sign + "Infinity"), parse(("" if sign else "-") + "Infinity")):
                    with self.assertRaises(Violation):
                        check(result[op], wrong, {})

    def test_divisors_and_per_call_c_errors(self):
        plan = a.monitored("zero")
        self.assertEqual(len(plan.steps), 30)
        for step in plan.steps[1:25]:
            fields = step.expect.fields
            self.assertFalse(fields["success"])
            for code in (16610, 4848403):
                bindings = {}
                check(fields["reply"], {"ok": 0., "code": code, "errmsg": "zero"}, bindings)
                error = {"code": code, "message": "zero", "domain": "server"}
                check(fields["error"], error, bindings)
                with self.assertRaises(Violation):
                    check(fields["error"], {**error, "code": 4848403 if code == 16610 else 16610}, bindings)
        self.assertTrue(all(s.expect.fields["success"] for s in plan.steps[25:]))

    def test_follow_up_only_after_plan_or_query_comparisons(self):
        for plan in [*a.histories(), *stable_client.ordinary(a.clients())]:
            first = 2 if plan.name.startswith("driver-") else 4
            self.assertFalse(run.independent_tail(plan, first - 1))
            self.assertTrue(run.independent_tail(plan, first))
            self.assertTrue(run.independent_tail(plan, len(plan.steps) - 1))
            changed = replace(plan, steps=(*plan.steps[:-1], plan.steps[0]))
            self.assertFalse(run.independent_tail(changed, first))

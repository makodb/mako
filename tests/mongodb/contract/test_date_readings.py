import unittest
from collections import Counter
from dataclasses import replace

import operator_usage
from mongo80 import date_readings as dates, expression_domains, find_constraints, operator_trials as trials
from mongo80 import pipeline_constraints, stable_client
from mongo80.calendar import Civil
from mongo80.client import ComparedCall
from mongo80.terms import Millis, Number, Unsupported, Violation, check, same_pattern


def on_client(reply, command):
    if "cursor" not in reply.fields:
        return reply
    cursor = reply.fields["cursor"]
    ns = command.request["database"] + "." + command.request["command"][command.command]
    cursor = replace(cursor, fields={**cursor.fields, "ns": ns})
    return replace(reply, fields={**reply.fields, "cursor": cursor})


class DisputedDates(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        def plans(driver):
            for module in (expression_domains, find_constraints, pipeline_constraints):
                yield from (p for p in module.cases(driver=driver) if dates.selected(p))
        cls.raw = list(plans(False))
        cls.clients = list(stable_client.ordinary(trials.monitored(h) for h in plans(True)))

    def test_only_selected_projection_and_assignment_obligations(self):
        counts = Counter()
        for raw, c in zip(self.raw, self.clients, strict=True):
            self.assertTrue(dates.selected(c))
            reject, read = raw.steps[2:]
            call, observed = c.steps[2:]
            self.assertEqual(call.subject, reject.subject)
            self.assertIsInstance(call, trials.RejectedCall)
            self.assertIsInstance(call, ComparedCall)
            self.assertEqual(call.review.rule, dates.CLIENT[reject.review.rule])
            primary, separate = call.expect.fields, call.review.expect.fields
            self.assertTrue(same_pattern(primary["events"], separate["events"]))
            self.assertTrue(separate["success"])
            self.assertIn("error", call.review.expect.absent)
            self.assertTrue(same_pattern(separate["reply"], on_client(reject.review.expect, call)))
            self.assertTrue(same_pattern(raw.steps[1].expect, reject.review.expect))
            counts[reject.command, reject.review.rule] += 1
            instant = (Civil(201, 7, 4).instant() if reject.review.rule == dates.YEAR
                       else Civil(2017, 2, 8, 12, 10, 40, 787).instant())
            if reject.command == "update":
                self.assertTrue(primary["success"])
                self.assertIn("writeErrors", primary["reply"].fields)
                self.assertEqual(reject.review.expect.fields["nModified"], Number(1, True))
                self.assertEqual(read.review.rule, dates.STORED)
                self.assertTrue(same_pattern(on_client(read.review.expect, observed), observed.review.expect.fields["reply"]))
                before, = read.expect.fields["cursor"].fields["firstBatch"]
                row, = read.review.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(row, dict(before, attempt=2))
                self.assertEqual(row["attempt"], 2)
                with self.assertRaises(Violation):
                    check(row, before, {})
            else:
                self.assertFalse(primary["success"])
                self.assertIsNone(read.review)
                row, = reject.review.expect.fields["cursor"].fields["firstBatch"]
                self.assertEqual(row, {"_id": 1, "result": instant})
            self.assertEqual(row["result"], instant)
            with self.assertRaises(Violation):
                check(row, dict(row, result=Millis(instant.value + 1)), {})
        self.assertEqual(counts, {(name, rule): n for name in ("aggregate", "find", "update")
                                  for rule, n in ((dates.ZONE, 2), (dates.YEAR, 1))})

    def test_no_second_reading_for_different_inputs(self):
        for plan in self.raw:
            seed, valid, reject, read = plan.steps
            other = replace(reject, request=valid.request, review=None)
            with self.assertRaises(Unsupported):
                dates.paired(replace(plan, steps=(seed, valid, other, read)))
        for plan in expression_domains.cases(driver=False):
            subject = plan.steps[-2].subject
            if subject.operator == "$dateFromString" and subject.condition in ("offset", "named", "year_only"):
                self.assertIsNone(plan.steps[-2].review)

    def test_successful_alternative_earns_no_rejection_credit(self):
        entries = [(step, n != 3, {"history": plan.name, "step": n})
                   for plan in self.raw + self.clients for n, step in enumerate(plan.steps, 1)]
        constraints = operator_usage.audit(entries)["constraints"]
        self.assertEqual(constraints["roles"]["expression"]["passedBoth"], 0)
        self.assertEqual(len(constraints["incomplete"]), 9)

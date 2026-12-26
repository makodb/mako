"""Check full-column predictions, cursor errors and independent MongoDB postconditions."""

from dataclasses import replace
import unittest

import contract
import run
from mongo80 import calendar_input, date_columns, date_math_cases as dates, stable_client
from mongo80 import zone_precedence as zone
from mongo80.terms import Millis, Unsupported, Violation, check, same_pattern


class DateInterpretations(unittest.TestCase):
    def test_every_column_is_reconstructed(self):
        compared = 0
        for op in ("$dateAdd", "$dateSubtract"):
            for plan in dates.direct_before_epoch(op):
                for index, step in enumerate(plan.steps[1:-1], 2):
                    self.assertTrue(run.independent_tail(plan, index))
                    self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps + plan.steps[-1:]), index))
                    primary = step.expect.fields["cursor"].fields["firstBatch"]
                    second = step.review.expect.fields["cursor"].fields["firstBatch"]
                    for a, b in zip(primary, second, strict=True):
                        self.assertEqual(set(a), set(b))
                        for key in a:
                            if key in ("_id", "millisecond"):
                                self.assertEqual(a[key], b[key])
                            else:
                                self.assertEqual(a[key].value, b[key].value + 1000)
                    compared += 1
        self.assertEqual(compared, 6)

    def test_wrong_original_and_cursor_continuation(self):
        before = dates.before_epoch()
        with self.assertRaises(Unsupported):
            date_columns.columns([{"_id": 1, "x": Millis(-1)}], before[:1],
                                 {"x": dates.move("$dateAdd", "second")}, "utc")
        call = next(p for p in stable_client.ordinary(dates.clients()) if p.name == "driver-pre_epoch").steps[1]
        self.assertEqual(call.review.rule, "client.signed_columns")
        self.assertEqual([e["name"] for e in call.expect.fields["events"]], ["aggregate", "getMore"])
        self.assertTrue(same_pattern(call.expect.fields["events"], call.review.expect.fields["events"]))
        self.assertEqual(call.review.expect.fields["rows"][0]["next"], Millis(-1))
        self.assertEqual(call.expect.fields["rows"][0]["next"], Millis(999))

    def test_repeated_zone_and_isolated_operands(self):
        new = list(zone.histories())
        old = next(p for p in calendar_input.histories() if p.name.endswith("zone_z"))
        self.assertTrue(same_pattern(new[0].steps[1].request["pipeline"], old.steps[1].request["pipeline"]))
        self.assertEqual(len(new), 11)
        for p in new:
            self.assertTrue(run.independent_tail(p, 2))
            self.assertFalse(run.independent_tail(p, 1))
            self.assertFalse(run.independent_tail(replace(p, steps=p.steps[:-1]), 2))
            error = p.steps[1].review.expect
            check(error, {"ok": 0, "code": 40485, "errmsg": "zone"}, {})
            with self.assertRaises(Violation):
                check(error, {"ok": 0, "code": 241, "errmsg": "text"}, {})

    def test_cursor_failures_keep_events_code_and_raw_error(self):
        for p in stable_client.ordinary(zone.clients()):
            self.assertTrue(run.independent_tail(p, 2))
            q = p.steps[1]
            expected = q.review.expect.fields
            self.assertEqual(expected["rows"], [])
            self.assertEqual(expected["error"].fields["code"], 40485)
            self.assertEqual(expected["errorReply"].fields["code"], 40485)
            self.assertTrue(same_pattern(q.expect.fields["events"], expected["events"]))

    def test_rule_sources_and_both_transports(self):
        rules = contract.rulebook()
        for driver, plans in ((False, list(zone.histories())), (True, list(stable_client.ordinary(zone.clients())))):
            used = {r for p in plans for step in p.steps for r in step.rules}
            used.update(p.steps[1].review.rule for p in plans)
            contract.validate(plans, {r: rules[r] for r in used}, "client" if driver else "wire")

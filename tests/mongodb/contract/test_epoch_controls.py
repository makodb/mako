from dataclasses import replace
import unittest

from mongo80 import arithmetic, epoch_controls as e, stable_client
from mongo80.terms import Long, Millis, Number, Violation, check, same_pattern
import run


class EpochControls(unittest.TestCase):
    def test_two_integer_widths_one_instant(self):
        for ms in (-999, 0, 999):
            part = Number(ms, True)
            for width in (int, Long):
                check(part, width(ms), {})
            for args in ([Millis(-1000), part], [part, Millis(-1000)]):
                self.assertEqual(arithmetic.calculate("$add", args, set()), Millis(-1000 + ms))
            self.assertEqual(arithmetic.calculate("$subtract", [Millis(0), part], set()), Millis(-ms))
        for bad in (Number(2.5), Number(0), Number(True, True), Number(2**63, True)):
            with self.assertRaises(ValueError):
                arithmetic.calculate("$add", [bad, Millis(0)], set())

    def test_component_sign_and_zero_identity(self):
        step = e.trial(None, driver=False).steps[1]
        self.assertIsNone(step.review)
        rows = step.expect.fields["cursor"].fields["firstBatch"]
        for row, original in zip(rows, e.rows(), strict=True):
            ms = original["v"].value
            self.assertIs(type(row["instant"]), Long)
            self.assertIs(type(row["signed"]), Long)
            self.assertEqual(row["instant"], ms)
            self.assertEqual(row["part"].value, ms % 1000)
            self.assertEqual(row["start"].value + row["part"].value, ms)
            self.assertEqual(row["signed"], -(abs(ms) % 1000) if ms < 0 else ms % 1000)
        self.assertEqual(len(rows), 42)
        for date, part, rem in ((-123456789, 211, -789), (-1000, 0, 0), (-1, 999, -1), (1, 1, 1)):
            first = next(r for r in rows if r["instant"] == date)
            self.assertEqual((first["part"].value, first["signed"]), (part, rem))

    def test_separate_control_and_same_c_event(self):
        data = e.rows()
        for args in e.arguments():
            w = e.trial(args, driver=False)
            c, = stable_client.ordinary([e.trial(args, driver=True)])
            s, call = w.steps[1], c.steps[1]
            self.assertEqual(s.request["pipeline"], call.request["pipeline"])
            primary = s.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(call.expect.fields["rows"], primary)
            if args[1] == "millisecond":
                self.assertIsNone(s.review)
                for row in primary:
                    self.assertEqual(row["direct"], row["elapsed"])
                continue
            other = s.review.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(call.review.expect.fields["rows"], other)
            self.assertTrue(same_pattern(call.expect.fields["events"], call.review.expect.fields["events"]))
            for a, b, doc in zip(primary, other, data, strict=True):
                ms = doc["v"].value
                self.assertEqual(a["calendar"], a["direct"])
                self.assertEqual(a["remainder"], b["direct"])
                self.assertEqual({**a, "direct": b["direct"]}, b)
                self.assertEqual(a["direct"].value - b["direct"].value, 1000 if ms < 0 and ms % 1000 else 0)
                if doc["delta"] == 0:
                    self.assertEqual(a["direct"], doc["v"])
            with self.assertRaises(Violation):
                check(primary, other, {})
            with self.assertRaises(Violation):
                check(other, primary, {})

    def test_only_independent_readback(self):
        for driver in (False, True):
            plan = e.trial(("$dateSubtract", "month", "utc"), driver=driver)
            if driver:
                plan, = stable_client.ordinary([plan])
            self.assertTrue(run.independent_tail(plan, 2))
            self.assertFalse(run.independent_tail(plan, 1))
            self.assertFalse(run.independent_tail(replace(plan, steps=(*plan.steps, plan.steps[-1])), 2))
            self.assertFalse(run.independent_tail(replace(plan, name=plan.name + "_changed"), 2))
        with self.assertRaises(ValueError):
            e.pipeline("$dateAdd", "second", "dst")

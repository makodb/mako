from dataclasses import replace
import unittest

from mongo80 import arithmetic, round_boundaries as b, stable_client
from mongo80.terms import Long, Violation, check, same_pattern
import run


def rows(query):
    return query.expect.fields["cursor"].fields["firstBatch"]


class RoundBoundaries(unittest.TestCase):
    def test_tag_only_on_int32_overflow(self):
        for h in b.histories():
            if "width" not in h.name:
                continue
            inputs = h.steps[0].request["documents"]
            q = h.steps[1]
            for source, p, a in zip(inputs, rows(q), rows(q.review), strict=True):
                x = source["x"]
                self.assertEqual(p["reference"], round(x, source["p"]))
                self.assertIs(type(p["reference"]), Long)
                self.assertIs(type(p["cut"]), int)
                widened = not -(2**31) <= p["reference"] < 2**31
                self.assertEqual(p["rounded"], "long" if widened else "int")
                self.assertEqual(a, {**p, "rounded": "int"})
                with self.assertRaises(Violation):
                    check(a, {**a, "reference": float(a["reference"])}, {})
            self.assertTrue(any(p["rounded"] == "long" for p in rows(q)))
            self.assertTrue(any(p["rounded"] == "int" for p in rows(q)))

    def test_half_a_decade_and_next_larger_place(self):
        for h in b.histories():
            if "leading" not in h.name:
                continue
            q = h.steps[1]
            for src, primary, alt in zip(h.steps[0].request["documents"], rows(q), rows(q.review), strict=True):
                value = int(arithmetic.decimal(src["x"]))
                k = len(str(abs(value)))
                self.assertEqual((src["p"], src["past"]), (-k, -k - 1))
                self.assertEqual(arithmetic.decimal(primary["rounded"]), round(value, -k))
                self.assertEqual(arithmetic.decimal(primary["cut"]), 0)
                self.assertEqual(arithmetic.decimal(primary["past"]), 0)
                self.assertTrue(same_pattern(alt, {**primary, "rounded": primary["cut"]}))
                self.assertEqual(same_pattern(alt, primary), abs(value) <= 5 * 10 ** (k - 1))
            with self.assertRaises(Violation):
                check(rows(q), rows(q.review), {})

    def test_untouched_events_and_frozen_readback(self):
        for raw, c in zip(b.histories(), stable_client.ordinary(b.clients()), strict=True):
            query, call = raw.steps[1], c.steps[1]
            self.assertTrue(same_pattern(call.expect.fields["events"], call.review.expect.fields["events"]))
            self.assertTrue(same_pattern(rows(query), call.expect.fields["rows"]))
            self.assertTrue(same_pattern(rows(query.review), call.review.expect.fields["rows"]))
            for p in (raw, c):
                self.assertTrue(run.independent_tail(p, 2))
                self.assertFalse(run.independent_tail(replace(p, steps=(*p.steps, p.steps[-1])), 2))

from dataclasses import replace
import unittest

from mongo80 import calendar, stable_client, zone_arguments as z
from mongo80.expressions import ExpressionFailure
from mongo80.terms import Millis, Unsupported, Violation, check, same_pattern
import run


class ZoneArguments(unittest.TestCase):
    def test_field_paths_vary_within_one_projection(self):
        plan = z.history("$dateFromString", driver=False, field=True)
        seed = plan.steps[0].request["documents"]
        self.assertEqual([row["zones"]["arg6"] for row in seed], ["-0530", "+04:45", "-00:37"])
        projected = plan.steps[7].expect.fields["cursor"].fields["firstBatch"]
        rows = [{"_id": n, "utc": Millis(0), "result": Millis(-minutes * 60000)}
                for n, minutes in enumerate((-330, 285, -37), 1)]
        check(projected, rows, {})
        for n in range(3):
            with self.assertRaises(Violation):
                check(projected, [dict(row, result=rows[n]["result"]) for row in rows], {})
        self.assertTrue(same_pattern(plan.steps[-1].expect.fields["cursor"].fields["firstBatch"], seed))

    def test_malformed_middle_argument_and_monitored_path(self):
        for op in z.OPS:
            raw = z.history(op, driver=False, field=True)
            client = next(stable_client.ordinary([z.monitored(op, field=True)]))
            source = raw.steps[0].request["documents"]
            for i, (step, call) in enumerate(zip(raw.steps[1:-1], client.steps[1:-1], strict=True)):
                self.assertIn("calendar.field_zone", step.rules)
                self.assertIn("client.field_zone", call.rules)
                key = "arg" + str(i)
                event, = call.expect.fields["events"]
                pipeline = event["command"].fields["pipeline"]
                self.assertTrue(same_pattern(pipeline, step.request["pipeline"]))
                self.assertEqual(pipeline[-1]["$project"]["result"][op]["timezone"], "$zones." + key)
                if len(z.VALID) <= i:
                    bad = (*calendar.BAD_ZONES, "Z")[i - len(z.VALID)]
                    self.assertEqual([r["zones"][key] for r in source], ["UTC", bad, "UTC"])
            for h in (raw, client):
                self.assertTrue(run.independent_tail(h, len(h.steps) - 1))
                self.assertFalse(run.independent_tail(replace(h, steps=(*h.steps[:-1], h.steps[0])), 2))

    def test_text_and_option_are_separate_languages(self):
        self.assertEqual(calendar.parse_text("1970-01-01T00:00:00.000Z"), Millis(0))
        self.assertEqual(calendar.zone_argument("Z", input_date=True), 0)
        with self.assertRaises(ExpressionFailure):
            calendar.zone_argument("Z")
        for name in calendar.BAD_ZONES:
            with self.assertRaises(ExpressionFailure) as context:
                calendar.zone_argument(name, input_date=True)
            self.assertEqual(context.exception.code, 40485)
        with self.assertRaises(Unsupported):
            calendar.zone_argument("NotInTheDomain")

    def test_utc_and_local_offset(self):
        h = z.history("$dateFromString", driver=False)
        for s, minutes in zip(h.steps[1:10], (0, 0, 0, 0, 0, 180, -330, 285, -37), strict=True):
            rows = s.expect.fields["cursor"].fields["firstBatch"]
            check(rows, [{"_id": 1, "utc": Millis(0), "result": Millis(-minutes * 60000)}], {})
            with self.assertRaises(Violation):
                check(rows, [{"_id": 1, "utc": Millis(0), "result": "fallback"}], {})

    def test_unknown_argument_is_not_a_parse_fallback(self):
        self.assertEqual((len(z.OPS), len(calendar.BAD_ZONES)), (21, 15))
        error = {"ok": 0., "code": 40485, "errmsg": "unknown zone"}
        for plan in z.histories():
            for q in plan.steps[10:-2]:
                check(q.expect, error, {})
                with self.assertRaises(Violation):
                    check(q.expect, {**error, "code": 241}, {})
            alias = plan.steps[-2]
            primary, other = alias.expect, alias.review.expect
            if plan.name.endswith("_dateFromString"):
                primary, other = other, primary
            check(primary, error, {})
            with self.assertRaises(Violation):
                check(other, error, {})
            self.assertTrue(same_pattern(other, plan.steps[1].expect))

    def test_driver_requires_one_server_code_on_the_same_command(self):
        for p in stable_client.ordinary(z.clients()):
            alias = p.steps[-2]
            a, b = alias.expect.fields, alias.review.expect.fields
            self.assertTrue(same_pattern(a["events"], b["events"]))
            self.assertNotEqual(a["success"], b["success"])
            failure = b if a["success"] else a
            check(failure["error"], {"code": 40485, "message": "zone", "domain": "server"}, {})
            with self.assertRaises(Violation):
                check(failure["error"], {"code": 241, "message": "zone", "domain": "server"}, {})
        for h in (z.history("$dateToParts", driver=False), next(stable_client.ordinary(z.clients()))):
            self.assertTrue(run.independent_tail(h, len(h.steps) - 1))
            self.assertFalse(run.independent_tail(h, 1))
            self.assertFalse(run.independent_tail(replace(h, steps=h.steps + h.steps[-1:]), 3))

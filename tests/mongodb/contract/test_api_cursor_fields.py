from dataclasses import replace
import unittest
from unittest.mock import patch

import bsoncodec
import driver
from mongo80 import api_cursor_fields as m
from mongo80.terms import Long, Violation, check, same_pattern
import run
import sources
import strict_fields


class StrictContinuation(unittest.TestCase):
    def test_admission_and_closed_cursor_are_distinct_comparisons(self):
        for plan in m.histories(driver=False):
            _, _, trial, good, _ = plan.steps
            self.assertEqual(trial.review.rule, "api.more_admitted")
            self.assertTrue(same_pattern(trial.review.expect, good.expect))
            self.assertEqual(good.review.rule, "api.more_closed")
            self.assertEqual(good.review.expect.fields["code"], 43)
            with self.assertRaises(Violation):
                check(trial.review.expect, {"ok": 0., "code": 43, "errmsg": "closed"}, {})
        for plan in m.histories(driver=True):
            for call in plan.steps[3:5]:
                self.assertEqual(call.review.rule, "client.more_admitted")
                primary, alternate = [e.fields["events"][0]["command"].fields for e in
                                      (call.expect, call.review.expect)]
                self.assertIs(alternate["getMore"], m.Kind.LIVE_CURSOR)
                self.assertEqual(primary["getMore"], m.Ref("handle", m.Kind.LIVE_CURSOR))
                self.assertTrue(same_pattern(primary, {**alternate, "getMore": primary["getMore"]}))
                self.assertIsNot(call.expect.fields["success"], call.review.expect.fields["success"])
            self.assertEqual(plan.steps[4].review.expect.fields["error"].fields["code"], 43)

    def test_defer_both_requests_until_the_find_handle_is_bound(self):
        with patch.object(driver, "_live_calls", side_effect=lambda binary, uri, plan, send: send):
            for plan in m.histories(driver=True):
                bindings = {}
                self.assertTrue(plan.name.startswith(driver.BOUND_CURSORS))
                send = driver.live_cursor_command(None, 22051, plan, bindings)
                for i in (3, 4):
                    with self.assertRaises(Violation):
                        send(i)
                bindings["handle"] = Long(2**44 + 9)
                for i in (3, 4):
                    cmd = bsoncodec.decode(send(i))["command"]
                    self.assertIs(type(cmd["getMore"]), Long)
                    self.assertEqual(cmd["getMore"], bindings["handle"])
                    self.assertNotIn("apiStrict", cmd)
                with self.assertRaises(ValueError):
                    driver.live_cursor_command(None, 22051, replace(plan, steps=plan.steps[:-1]), {})

    def test_both_getmore_fields_on_both_paths(self):
        roots = strict_fields.roots(strict_fields.inventory(sources.rows("declarations")), {"getMore"})
        self.assertEqual(roots, {("getMore", path) for path in m.FIELDS})
        for driver in (False, True):
            for h in m.histories(driver=driver):
                seed, opened, trial, good, read = h.steps[-5:]
                a, b = [s.request["command"] if driver else s.request for s in (trial, good)]
                path, = set(a) - set(b)
                self.assertTrue(same_pattern(a, {**b, path: m.FIELDS[path]}) if driver else
                                same_pattern({k: v for k, v in a.items() if k != path}, b))
                self.assertEqual(a[path], m.FIELDS[path])
                self.assertEqual(a["getMore"], m.Ref("handle", m.Kind.LIVE_CURSOR))
                if driver:
                    for s in (trial, good):
                        event = s.expect.fields["events"][0]["command"].fields
                        self.assertTrue(event["apiStrict"])
                        self.assertEqual(event["getMore"], a["getMore"])
                    self.assertEqual(trial.expect.fields["error"].fields["code"], 323)

    def test_live_handle_bound_before_rejection_and_consumed_after(self):
        h = next(m.histories(driver=False))
        _, opened, trial, good, read = h.steps
        ns = opened.request["$db"] + "." + m.COLL
        live = Long(11)
        bindings = {}
        opening = {"ns": ns, "id": live, "firstBatch": m.ROWS[:1]}
        check(opened.expect.fields["cursor"], opening, bindings)
        check(trial.request["getMore"], live, bindings)
        check(good.request["getMore"], live, bindings)
        with self.assertRaises(Violation):
            check(good.request["getMore"], Long(12), bindings)
        rest = {"ns": ns, "id": Long(0), "nextBatch": m.ROWS[1:]}
        pattern = good.expect.fields["cursor"]
        check(pattern, rest, bindings)
        for mutation in ({"id": live}, {"nextBatch": m.ROWS[2:]}, {"nextBatch": m.ROWS}):
            with self.assertRaises(Violation):
                check(pattern, {**rest, **mutation}, bindings)
        self.assertFalse(run.independent_tail(h, 2))
        self.assertTrue(run.independent_tail(h, 3))
        self.assertFalse(run.independent_tail(replace(h, steps=(*h.steps[:-2], read, read)), 3))

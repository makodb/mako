"""Field membership and seconds are separate from child types and read mode."""

from dataclasses import replace
import unittest

import run
from mongo80 import declared_sessions as sessions, idl_callbacks as constraints
from mongo80 import request_metadata, stable_client
from mongo80.terms import Long, Number, Ref, same_pattern


class RequestConditions(unittest.TestCase):
    def test_parent_keys_and_selector_omissions(self):
        check = constraints.CALLBACKS[constraints.PARENT].check
        full = {"id": Ref("owner"), "uid": sessions.UNUSED_UID}
        self.assertTrue(check(full, {}, "lsid"))
        for bad in ({}, {"id": full["id"]}, {"uid": full["uid"]}, {**full, "txnUUID": full["id"]},
                    {**full, "txnNumber": Long(4)}, {**full, "extra": 0}):
            self.assertFalse(check(bad, {}, "lsid"))
        self.assertIsNone(check(Ref("selector"), {}, "lsid"))
        for driver in (False, True):
            plans = list(sessions.histories(driver=driver))
            self.assertEqual(len(plans), 33)
            for missing, plan in zip(("empty", "owner_only"), plans[-2:], strict=True):
                if driver:
                    plan, = stable_client.ordinary([plan])
                position = 2 if driver else 3
                bad, after, repaired = plan.steps[position:position + 3]
                def request(s):
                    return s.request["command"] if driver else s.request

                old, new = (request(s)[sessions.PATTERNS][0]["lsid"] for s in (bad, repaired))
                self.assertEqual(old, {} if missing == "empty" else {"uid": new["uid"]})
                self.assertEqual(set(new), {"id", "uid"})
                if driver:
                    self.assertFalse(bad.expect.fields["success"])
                    self.assertTrue(same_pattern(after.expect, plan.steps[position + 3].expect))
                else:
                    self.assertEqual(bad.expect.fields["code"], 40414)
                    opened = plan.steps[2].expect.fields["cursor"].fields["id"]
                    self.assertEqual(after.request["getMore"].name, opened.name)
                    self.assertEqual(after.request["lsid"], {"id": new["id"]})
                self.assertTrue(run.independent_tail(plan, position + 1))

    def test_command_age_and_read_mode_are_separate(self):
        check = constraints.CALLBACKS[constraints.STALENESS].check
        from mongo80 import decimal128
        for value in (Long(2**31), 120.5, float("inf"), float("nan"), True, "90",
                      decimal128.parse("90.0000000000000000000001"), decimal128.parse("NaN")):
            self.assertIsNone(check(value, {}, "maxStalenessSeconds"))
        for value in (0.0, 90.0, 120.0, decimal128.parse("120.00")):
            self.assertTrue(check(value, {}, "maxStalenessSeconds"))
        for value in (89.0, -1.0, decimal128.parse("89.00")):
            self.assertFalse(check(value, {}, "maxStalenessSeconds"))
        self.assertFalse(check(Long(2**63 - 1), {}, "maxStalenessSeconds"))
        modes = set()
        for plan in request_metadata.wire_staleness():
            _, *steps = plan.steps
            counts = [s for s in steps if s.command == "count"]
            prefs = [s.request["$readPreference"] for s in counts]
            mode, = {p["mode"] for p in prefs}
            width, = {type(p["maxStalenessSeconds"]) for p in prefs}
            modes.add((mode, width))
            ages = [p["maxStalenessSeconds"] for p in prefs]
            self.assertEqual(ages, [-1, 1, 89, 0, 90, 91, 2**31 - 1])
            for i, age in enumerate(ages):
                self.assertEqual(check(age, {}, "maxStalenessSeconds"), i >= 3)
                self.assertEqual(counts[i].expect.fields["ok"], Number(int(i >= 3)))
                if i in (1, 2):
                    self.assertEqual(counts[i].expect.fields["code"], Number(160, True))
            self.assertEqual([s.request["$readPreference"] for s in steps if s.command == "find"], prefs[3:])
            self.assertTrue(run.independent_tail(plan, 2))
            self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), 2))
        self.assertEqual(modes, {(m, t) for m in ("nearest", "secondaryPreferred") for t in (int, Long)})

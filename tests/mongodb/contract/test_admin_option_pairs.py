"""Option controls with a fresh standalone or private replica member."""

from dataclasses import replace
import unittest

import driver
import ledger
import option_evidence
import run
from mongo80 import admin_option_pairs as cases, replica, stable_client
from mongo80.terms import Binary, Violation, check, resolve


class AdminOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = {h.name[len(cases.PREFIX):]: h for h in cases.histories(driver=False)}
        cls.client = {h.name[len("driver-" + cases.PREFIX):]: h
                      for h in stable_client.ordinary(cases.histories(driver=True))}

    def test_same_field_pairs_and_profile_rules(self):
        raw = list(self.raw.values())
        _, manual = ledger.options(raw)
        data = option_evidence.planned({k: manual[k] for k in cases.SCOPE}, raw)
        self.assertEqual(data["totals"]["typePair"]["planned"], 14)
        self.assertEqual({r["path"] for r in data["options"] if "valuePair" in r},
                         {"size", "minRetentionHours", "defaultReadConcern", "defaultWriteConcern",
                          "reason", "freeSpaceTargetMB"})
        for name, plan in self.raw.items():
            client = self.client[name]
            for i, (step, call) in enumerate(zip(plan.steps, client.steps, strict=True), 1):
                self.assertEqual(step.command, call.command)
                self.assertEqual("client.option_direct" in call.rules, plan.profile == "replica")
                event, = call.expect.fields["events"]
                expected = {"mode": "primaryPreferred"} if plan.profile == "replica" else None
                self.assertEqual(event["command"].fields.get("$readPreference"), expected)
                if step.invalid_type:
                    self.assertTrue(run.independent_tail(plan, i))
                    self.assertTrue(run.independent_tail(client, i))
                    self.assertFalse(call.expect.fields["success"])
                    self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), i))

    def test_one_member_revision_and_command_order(self):
        raw = self.raw["config"]
        calls = self.client["config"]
        bound = {"member": "localhost:22551", "version": 40}
        requests = [resolve(s.request, bound) for s in calls.steps if s.command == "replSetReconfig"]
        expected = {"_id": replica.SET_NAME, "members": [{"_id": 0, "host": bound["member"], "tags": {"region": "east"}}],
                    "version": 41}
        self.assertEqual([r["command"]["replSetReconfig"] for r in requests], [expected] * 2)
        self.assertEqual([r["command"]["force"] for r in requests], [False, False])
        self.assertEqual([r["command"]["maxTimeMS"] for r in requests], [Binary(b"wrong"), 30000])
        separate = self.client["config_force"]
        self.assertEqual({name for name in driver.ADMIN_CONFIGS if name.startswith("driver-admin_type_")},
                         {calls.name, separate.name})
        self.assertEqual([run.independent_tail(separate, i) for i in range(1, 7)],
                         [False, False, True, True, True, False])
        fixed = [resolve(s.request, bound)["command"] for s in separate.steps if s.command == "replSetReconfig"]
        self.assertEqual([c["replSetReconfig"] for c in fixed], [expected] * 2)
        self.assertEqual([c["force"] for c in fixed], [Binary(b"wrong"), False])
        self.assertEqual([c["maxTimeMS"] for c in fixed], [30000, 30000])
        for i, s in enumerate(raw.steps):
            if s.command == "replSetReconfig" and s.invalid_type:
                self.assertEqual(raw.steps[i + 1], raw.steps[4])
        altered = replace(calls, steps=calls.steps[1:])
        with self.assertRaisesRegex(ValueError, "single-voter"):
            driver.live_admin_config(None, 22551, altered, bound)

    def test_failed_resize_preserves_both_settings(self):
        plan = self.raw["resize"]
        start = plan.steps[1:3]
        for i in (3, 6, 9, 12):
            self.assertEqual(plan.steps[i + 1:i + 3], start)
        last = plan.steps[-3:]
        self.assertEqual(last[0].expect, cases.oplog.size_reply(1024, cases.oplog.MIB))
        self.assertEqual(last[1].expect, cases.oplog.size_reply(1024, 1))
        self.assertEqual(last[2], cases.oplog.retention(2.5))
        with self.assertRaises(Violation):
            check(last[2].expect, {"ok": 1, "oplogTruncation": {"oplogMinRetentionHours": 1.5}}, {})

    def test_default_revision_remains_identical_including_both_times(self):
        reads = [s for s in self.raw["concerns"].steps if s.command == "getDefaultRWConcern"]
        self.assertEqual(len(reads), 8)
        self.assertEqual(reads[1:6], [reads[1]] * 5)
        for name in ("updateOpTime", "updateWallClockTime"):
            self.assertEqual(reads[0].expect.fields[name].name, reads[1].expect.fields[name].name)
            self.assertNotEqual(reads[-2].expect.fields[name].name, reads[1].expect.fields[name].name)
            self.assertEqual(reads[-2].expect.fields[name].name, reads[-1].expect.fields[name].name)

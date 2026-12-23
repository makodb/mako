from collections import Counter
from dataclasses import replace
from itertools import product
import unittest

import contract
from mongo80 import read_admission as rc, replica, routing
from mongo80.terms import Long, Violation, check
import run


class ReadAdmissionTests(unittest.TestCase):
    def test_each_write_position_is_checked_on_both_endpoints_with_each_default(self):
        seen = Counter()
        for p in rc.histories():
            if not p.name.startswith("rc_write_"):
                continue
            source = next(s.expect.fields for s in p.steps if s.command == "getDefaultRWConcern")
            setting = source["defaultReadConcern"].fields["level"]
            level = setting if source["defaultReadConcernSource"] == "global" else None
            for s in p.steps:
                if not {"rc.outside", "rc.first", "rc.later"}.intersection(s.rules):
                    continue
                req = s.request
                location = ("first" if req.get("startTransaction") else "later" if "autocommit" in req
                            else "session" if "lsid" in req else "plain")
                explicit = req["readConcern"]["level"]
                seen[level, s.on_member, s.command, location, explicit] += 1
                if location in ("first", "later"):
                    self.assertIs(type(req["txnNumber"]), Long)
                    self.assertIs(req["autocommit"], False)
                valid = location == "first" or location in ("plain", "session") and explicit == "local"
                self.assertEqual(s.expect.fields["ok"].value, int(valid))
                if not valid:
                    self.assertEqual(s.expect.fields["code"].value, 72)
                    with self.assertRaises(Violation):
                        check(s.expect, {"ok": 0, "code": 72, "errmsg": "bad", "writeErrors": []}, {})
        expected = Counter()
        for default, direct, cmd in product((None, "local", "majority", "available"), (False, True),
                                            ("insert", "update", "delete", "findAndModify")):
            for where in ("plain", "session", "first", "later"):
                levels = ["local", "majority", "snapshot"]
                if where in ("plain", "session"):
                    levels.extend(("linearizable", "available"))
                for level in levels:
                    expected[default, direct, cmd, where, level] += 1
        self.assertEqual(len(expected), 512)
        self.assertEqual(seen, expected)

    def test_abort_reverses_guard_and_disallows_trial_mutation(self):
        for cmd in rc.WRITES:
            guard, trial, abort, observe = rc.scenario("db", 8, cmd, "later", "local")
            self.assertIs(guard.request["startTransaction"], True)
            self.assertNotIn("readConcern", guard.request)
            self.assertEqual(guard.request["txnNumber"], trial.request["txnNumber"])
            self.assertEqual(abort.command, "abortTransaction")
            self.assertNotIn("lsid", observe.request)
            def read(rows):
                check(observe.expect, {"ok": 1, "cursor": {"id": Long(0), "ns": "db.items",
                                                           "firstBatch": rows}}, {})
            original = [] if cmd == "insert" else [{"_id": 8, "v": 0}]
            read([rc.GUARD, *original])
            for bad in ([{"_id": 0, "v": 1}, *original], [rc.GUARD, {"_id": 8, "v": 1}]):
                with self.assertRaises(Violation):
                    read(bad)

    def test_global_settings_are_isolated_and_direct_addresses_are_frozen(self):
        plans = [routing.bootstrap(), *(rc.writes(level, True) for level in rc.DEFAULTS)]
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), 4)
        for profile, group in groups:
            self.assertEqual(profile, replica.ROUTER)
            self.assertEqual(len(group), 2)
            self.assertEqual(group[0], routing.bootstrap())
        p = plans[-1]
        changed = replace(p, steps=(*p.steps[:-1], replace(p.steps[-1], on_member=False)))
        with self.assertRaisesRegex(ValueError, "read concern schedule"):
            contract.validate([changed], contract.rulebook())

    def test_invalid_starts_retire_the_transaction_and_repetition_keeps_it_committable(self):
        for profile in ("replica", replica.ROUTER):
            p = rc.isolation(profile)
            invalid = [i for i, s in enumerate(p.steps) if "rc.invalid" in s.rules and "readConcern" in s.request]
            self.assertEqual(len(invalid), 3)
            for i in invalid:
                read, abort = p.steps[i + 1:i + 3]
                self.assertEqual([read.command, abort.command], ["find", "abortTransaction"])
                for step in (read, abort):
                    check(step.expect, {"ok": 0, "code": 251, "errmsg": "gone"}, {})
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1}, {})
            repeat = [i for i, s in enumerate(p.steps) if "rc.repeat" in s.rules and "startTransaction" in s.request]
            self.assertEqual(len(repeat), 2)
            for i in repeat:
                start, refused, end = p.steps[i:i + 3]
                self.assertEqual(start.request, {**refused.request, "startTransaction": True})
                self.assertEqual(refused.expect.fields["code"].value, 72)
                self.assertEqual(end.command, "commitTransaction")
                check(end.expect, {"ok": 1}, {})

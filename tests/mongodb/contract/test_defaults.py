import unittest

import contract
import run
from mongo80 import defaults, replica
from mongo80.terms import Millis, Timestamp, Unsupported, Violation, check


class DefaultConcernTests(unittest.TestCase):
    def test_implicit_values_origins_and_cache_time_are_required(self):
        d = defaults.Defaults("fresh")
        d.get()
        step, = d.model.steps
        self.assertEqual(step.review.rule, "defaults.omission")
        reply = {"ok": 1, "defaultReadConcernSource": "implicit", "defaultWriteConcernSource": "implicit",
                 "localUpdateWallClockTime": Millis(1234)}
        with self.assertRaises(Violation):
            check(step.expect, reply, {})
        check(step.review.expect, reply, {})
        effective = {**reply, "defaultReadConcern": {"level": "local"}, "defaultWriteConcern": {"w": "majority"}}
        check(step.expect, effective, {})
        with self.assertRaises(Violation):
            check(step.review.expect, effective, {})
        for invalid in ({"defaultReadConcern": {"level": "majority"}}, {"defaultWriteConcern": {"w": 1}},
                        {"defaultWriteConcernSource": "global"}, {"updateOpTime": Timestamp(1)},
                        {"localUpdateWallClockTime": 1234}, {"updateWallClockTime": Millis(1234)}):
            with self.assertRaises(Violation):
                check(step.expect, {**effective, **invalid}, {})

    def test_cache_and_disk_retain_revision_after_invalid_request(self):
        d = defaults.configured("revision")
        d.set(read={"level": "local"}, write={"w": 0})
        d.get()
        self.assertEqual(d.revision, 1)
        self.assertEqual(d.read, {"level": "majority"})
        self.assertEqual(d.write, {"w": 1, "wtimeout": 500})
        reply = {"ok": 1, "defaultReadConcernSource": "global", "defaultWriteConcernSource": "global",
                 "defaultReadConcern": d.read, "defaultWriteConcern": d.write, "updateOpTime": Timestamp(5),
                 "updateWallClockTime": Millis(73), "localUpdateWallClockTime": Millis(74)}
        env = {}
        _, disk, cache, invalid, current = d.model.steps
        check(disk.expect, reply, env)
        self.assertEqual(invalid.expect.fields["ok"].value, 0)
        for step in (cache, current):
            valid = {**reply, "localUpdateWallClockTime": Millis(79)}
            if step is cache:
                valid["inMemory"] = True
            check(step.expect, valid, env)
            with self.assertRaises(Violation):
                check(step.expect, {**valid, "inMemory": step is not cache}, env)
            for change in ({"updateWallClockTime": Millis(79)}, {"updateOpTime": Timestamp(6)},
                           {"defaultReadConcern": {"level": "local"}}, {"defaultWriteConcern": {"w": 1}}):
                with self.assertRaises(Violation):
                    check(step.expect, {**valid, **change}, env)

    def test_unsatisfied_acknowledgment_is_not_a_write_error(self):
        plan = next(p for p in defaults.histories() if p.name == "defaults_operation")
        writes = [s for s in plan.steps if s.command == "insert"]
        self.assertEqual(["writeConcernError" in s.expect.fields for s in writes], [True, False, False, True])
        self.assertEqual(["writeConcern" in s.request for s in writes], [False, True, False, True])
        wc = {"w": 2, "wtimeout": 500, "provenance": "customDefault"}
        err = {"code": 100, "errmsg": "insufficient members", "errInfo": {"writeConcern": wc}}
        result = {"ok": 1, "n": 1, "writeConcernError": err}
        check(writes[0].expect, result, {})
        for step in writes[1:]:
            with self.assertRaises(Violation):
                check(step.expect, result, {})
        with self.assertRaises(Violation):
            check(writes[0].expect, {**result, "writeErrors": [err]}, {})
        wc["provenance"] = "clientSupplied"
        check(writes[-1].expect, result, {})
        rows = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual([r["_id"] for r in rows], [1, 2, 3, 4])

    def test_reject_unmodeled_options_without_advancing_revision(self):
        d = defaults.Defaults("guards")
        for options in ({"write": {"w": True}}, {"write": {"w": "region"}},
                        {"read": {"level": "local", "afterClusterTime": Timestamp(4)}}):
            with self.assertRaises(Unsupported):
                d.set(**options)
        self.assertEqual(d.model.steps, [])
        d.set(write={"w": 2})
        for value in (None, True):
            with self.assertRaises(Unsupported):
                d.insert(1, value)
        self.assertFalse(d.model.state.data)

    def test_direct_simple_command_preference_is_a_transport_obligation(self):
        plan, = defaults.clients()
        first = plan.steps[0]
        cmd = first.request["command"]
        event, = first.expect.fields["events"]
        self.assertNotIn("$readPreference", cmd)
        check(event["command"], {**cmd, "$readPreference": {"mode": "primaryPreferred"}}, {})
        for change in ({}, {"$readPreference": {"mode": "primary"}}):
            with self.assertRaises(Violation):
                check(event["command"], {**cmd, **change}, {})

    def test_each_settings_writer_has_its_own_fresh_primary(self):
        plans = run.selected("defaults", None)
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), 5)
        for profile, group in groups:
            self.assertEqual(profile, "replica")
            self.assertEqual(len(group), 2)
            self.assertEqual(group[0].name, replica.BOOTSTRAP)
            isolated = list(run.deployments(run.selected("defaults", group[1].name)))
            self.assertEqual(isolated, [(profile, group)])
        self.assertEqual(sum(len(g) for _, g in groups) - len(plans), 4)
        self.assertEqual(len(contract.compile_plans("defaults")), 5)

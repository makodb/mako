from dataclasses import replace
import unittest

import contract
import voter_target
from mongo80 import read_isolation as model, sync_chaining, voters
from mongo80.terms import Kind, Long, Millis, Ref, SnapshotWindow, Timestamp, Unsupported, Violation, check, resolve


TIMES = {model.SEED.name: Timestamp(100), model.LOCAL.name: Timestamp(102), model.ACK.name: Timestamp(103)}


def cursor(rows, stamp):
    return {"ok": 1, "cursor": {"id": Long(0), "ns": model.NS, "firstBatch": rows, "atClusterTime": stamp}}


class ReadIsolationTests(unittest.TestCase):
    def test_only_complete_private_schedules_can_suspend_voters(self):
        plans = [p for p in sync_chaining.histories() if p.name in model.NAMES]
        self.assertEqual(plans, model.histories())
        for plan in model.histories():
            group = [voters.bootstrap(), plan]
            self.assertTrue(voter_target.chaining_selection(group))
            controls = [step for step in plan.steps if isinstance(step, sync_chaining.Controlled)]
            first, second = controls
            expected = ["right"] if plan.name == model.NAMES[2] else ["left", "right"]
            self.assertEqual([c.via for c in first.before], [role for role in expected for _ in range(2)])
            self.assertEqual([c.via for c in second.before], expected)
            self.assertTrue(all(c.request["mode"] == "off" for c in second.before))
            for omit in (first, second):
                steps = tuple(s for s in plan.steps if s is not omit)
                with self.assertRaises(ValueError):
                    voter_target.chaining_selection([group[0], replace(plan, steps=steps)])
            with self.assertRaises(ValueError):
                voter_target.chaining_selection([plan])

    def test_committed_timestamp_interval_and_exact_prefix(self):
        snapshots = [s for s in model.snapshots() if "isolation.snapshot" in s.rules]
        self.assertEqual(len(snapshots), 18)
        for step in snapshots:
            rc = step.request["readConcern"]
            exact = "atClusterTime" in rc
            for t in ([100] if exact else [100, 101]):
                check(step.expect, cursor(model.BEFORE, Timestamp(t)), TIMES)
            for t in (Timestamp(99), Timestamp(102), None, 100):
                with self.assertRaises(Violation):
                    check(step.expect, cursor(model.BEFORE, t), TIMES)
            for wrong in ([], model.AFTER):
                with self.assertRaises(Violation):
                    check(step.expect, cursor(wrong, Timestamp(100)), TIMES)
        for args in ((model.SEED, model.SEED), (Ref("date", Kind.WALL_TIME), model.LOCAL)):
            with self.assertRaises(Unsupported):
                SnapshotWindow(*args)

    def test_expiration_cannot_be_satisfied_by_success_partial_data_or_other_error(self):
        errors = [s for h in model.histories() for s in h.steps if s.expect.fields["ok"].value == 0]
        self.assertEqual(len(errors), 12 + 8 + 1)
        reply = {"ok": 0, "code": 50, "codeName": "MaxTimeMSExpired", "errmsg": "deadline"}
        for step in errors:
            self.assertIsNone(step.pending)
            self.assertEqual(step.request["maxTimeMS"], 1000 if "isolation.wait_snapshot" in step.rules else 1500)
            rc = resolve(step.request["readConcern"], TIMES)
            self.assertEqual(rc.get("atClusterTime", rc.get("afterClusterTime")), Timestamp(102))
            check(step.expect, reply, {})
            for bad in ({"ok": 1}, {"code": 64}, {"codeName": "WriteConcernFailed"},
                        {"cursor": {}}, {"n": 0}, {"values": []}):
                with self.assertRaises(Violation):
                    check(step.expect, {**reply, **bad}, {})

    def test_session_time_bound_and_default_level_both_survive_timeout(self):
        steps = list(model.causal())
        blocked, released = (s for s in steps if "isolation.causal" in s.rules)
        write = next(s for s in steps if s.command == "insert" and "lsid" in s.request)
        self.assertEqual(write.request["writeConcern"]["w"], 1)
        for step in (blocked, released):
            self.assertEqual(step.request["lsid"], write.request["lsid"])
            self.assertEqual(step.request["readConcern"], {"afterClusterTime": model.LOCAL})
        check(released.expect, cursor(model.FINAL, Timestamp(103)), {})
        with self.assertRaises(Violation):
            check(released.expect, cursor(model.AFTER, Timestamp(102)), {})
        for rule in ("isolation.wait_default", "isolation.wait_majority", "isolation.local", "isolation.default"):
            self.assertEqual({s.command for s in steps if rule in s.rules}, set(model.COMMANDS))

    def test_inherited_counter_uses_promoted_level_and_exact_increment(self):
        def status(**counts):
            return {"ok": 1, "readConcernCounters": {"nonTransactionOps": {"noneInfo": {"CWRC": counts}}}}

        steps = [s for s in model.causal() if s.command == "serverStatus"]
        for index, level in enumerate(("majority", "local")):
            first, second = steps[2 * index:2 * index + 2]
            env = {}
            check(first.expect, status(**{level: Long(7)}), env)
            check(second.expect, status(**{level: Long(8)}), env)
            for wrong in (status(**{level: Long(7)}), status(**{level: Long(9)}), status(**{level: 8}),
                          status(available=Long(8))):
                with self.assertRaises(Violation):
                    check(second.expect, wrong, env)

    def test_stale_settings_cannot_observe_part_of_the_new_revision(self):
        env = {"updateOpTime1": Timestamp(20), "updateWallClockTime1": Millis(123)}
        old = {"ok": 1, "defaultReadConcern": {"level": "local"}, "defaultWriteConcern": {"w": "majority"},
               "defaultReadConcernSource": "global", "defaultWriteConcernSource": "global",
               "updateOpTime": Timestamp(20), "updateWallClockTime": Millis(123), "localUpdateWallClockTime": Millis(200)}
        stale = [s for s in model.stale() if "isolation.stale" in s.rules]
        self.assertEqual([s.request["inMemory"] for s in stale], [True, False, True])
        for step in stale:
            self.assertEqual(step.via, "right")
            self.assertIsNone(step.pending)
            body = dict(old, inMemory=True) if step.request["inMemory"] else old
            check(step.expect, body, env)
            for k, v in (("updateOpTime", Timestamp(22)), ("defaultReadConcern", {"level": "majority"}),
                         ("defaultWriteConcern", {"w": 2, "wtimeout": 5000})):
                with self.assertRaises(Violation):
                    check(step.expect, {**body, k: v}, env)

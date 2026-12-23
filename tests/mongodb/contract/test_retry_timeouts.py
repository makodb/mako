from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import retry_timeouts as wait, replica, voters
from mongo80.terms import Long, Timestamp, Violation, check
import run
import voter_target


class TimeoutTests(unittest.TestCase):
    def test_only_the_reviewed_schedule_has_replication_controls(self):
        plan, = group = run.selected(wait.SUITE, None)
        self.assertEqual(plan, wait.history())
        self.assertTrue(voter_target.timeout_selection(group))
        self.assertEqual(list(run.deployments(group)), [(replica.VOTERS, group)])
        self.assertNotIn(plan, contract.compile_plans("all"))
        self.assertRaises(ValueError, voter_target.timeout_selection, [voters.bootstrap(), plan])
        for target in ("memory", "durable"):
            self.assertRaises(ValueError, voter_target.deployment, target, None, None, group)
        i, first = next((i, s) for i, s in enumerate(plan.steps) if getattr(s, "before", None))
        for changed in (replace(first, slot=True), replace(first, before=first.before[:1]),
                        replace(first, before=(replace(first.before[0], via="primary"), *first.before[1:]))):
            forged = replace(plan, steps=(*plan.steps[:i], changed, *plan.steps[i + 1:]))
            self.assertRaises(ValueError, voter_target.timeout_selection, [forged])
            self.assertRaises(ValueError, contract.validate, [forged], contract.rulebook())

    def test_two_connections_reuse_their_prior_writes(self):
        steps = wait.history().steps
        starts = [i for i, s in enumerate(steps) if getattr(s, "before", None) == wait.controls(True)
                  and "txnNumber" in s.request]
        self.assertEqual(len(starts), 8)
        for channel, i in enumerate(starts, 1):
            operations = [steps[i + t] for t in (0, 1, 2, 5, 6)]
            self.assertEqual([run.connection_key(5, op) for op in operations],
                             [5, (5, channel), 5, 5, (5, channel)])
            self.assertTrue(all(s.request == operations[0].request for s in operations))
            self.assertEqual(operations[0].request["writeConcern"], {"w": "majority", "wtimeout": 200})
            self.assertEqual([s.slot for s in steps[i + 3:i + 5]], [0, channel])
            for s in steps[i + 3:i + 5]:
                self.assertNotIn("writeConcern", s.request)
                self.assertEqual(s.request["insert"], "marker")
            self.assertEqual(steps[i + 7].before, wait.controls(False))
            self.assertEqual(steps[i + 7].request["writeConcern"]["w"], 3)
        final, = [s for s in steps if "wait.rows" in s.rules][-1:]
        self.assertEqual(final.expect.fields["cursor"].fields["firstBatch"],
                         [{"_id": 30}, {"_id": 60, "x": 1}, {"_id": 80}, {"_id": 90},
                          {"_id": 140}, {"_id": 150}])

    def test_timeout_is_a_separate_failure_from_the_command(self):
        error = {"code": 64, "codeName": "WriteConcernFailed", "errmsg": "timeout",
                 "errInfo": {"wtimeout": True, "writeConcern": {**wait.ACK, "provenance": "clientSupplied"}}}
        ack = {"ok": 1, "n": 2, "writeConcernError": error}
        first = next(s for s in wait.history().steps if getattr(s, "before", None) == wait.controls(True))
        check(first.expect, ack, {})
        for extra in ({"ok": 0}, {"writeErrors": []}, {"writeConcernError": None},
                      {"writeConcernError": {**error, "errInfo": {"wtimeout": True}}},
                      {"writeConcernError": {**error, "code": 100}}):
            self.assertRaises(Violation, check, first.expect, {**ack, **extra}, {})
        abort = [s for s in wait.history().steps if "wait.finish" in s.rules and s.command == "abortTransaction"]
        self.assertEqual(len(abort), 5)
        check(abort[0].expect, {"ok": 1, "writeConcernError": error}, {})
        repeated = {"ok": 0, "code": 251, "errmsg": "ended", "writeConcernError": error}
        for retry in abort[1:]:
            check(retry.expect, repeated, {})
            self.assertRaises(Violation, check, retry.expect, {"ok": 0, "code": 251, "errmsg": "ended"}, {})

    def test_preparation_time_cannot_move_on_retry(self):
        calls = [s for s in wait.history().steps if s.command == "prepareTransaction"]
        self.assertEqual(len(calls), 7)
        env = {}
        for s in calls[:5]:
            check(s.expect.fields["prepareTimestamp"], Timestamp(200), env)
        self.assertRaises(Violation, check, calls[1].expect.fields["prepareTimestamp"], Timestamp(201), env)

    def test_each_pause_waits_for_a_new_entry_and_is_released_on_exit(self):
        with patch("voter_target.targets.available_port", side_effect=range(22000, 22006)):
            group = voter_target.TimeoutGroup("mongodb", None, None)
        group.roles = {"primary": 2, "left": 0, "right": 1}
        with patch("voter_target.wire.connect") as connect, patch("voter_target.wire.observe") as observe:
            observe.side_effect = [{"ok": 1, "count": Long(4)}, {"ok": 1}, {"ok": 1}]
            group.fixture(wait.controls(True)[0])
            self.assertEqual(group.paused, {"left"})
            group.close()
            self.assertFalse(group.paused)
            self.assertEqual([call.args for call in connect.call_args_list], [(22000,), (22000,)])
            bodies = [call.args[2].request for call in observe.call_args_list]
            self.assertEqual(bodies[1]["timesEntered"], 5)
            self.assertEqual(bodies[2]["mode"], "off")
        for bad in (False, -1, 1.1, 2**31):
            self.assertRaises(ValueError, wait.controls(True)[1].wait_after, bad)

    def test_default_counters_are_independent_of_elapsed_time_and_num(self):
        def status(num=7, elapsed=100, timeouts=5, inherited=1, impossible=2):
            values = {"wtime": {"num": num, "totalMillis": elapsed}, "wtimeouts": Long(timeouts),
                      "default": {"wtimeouts": Long(inherited), "unsatisfiable": Long(impossible)}}
            return {"ok": 1, "metrics": {"getLastError": values}}
        env = {}
        check(wait.metrics().expect, status(), env)
        identical = wait.metrics(waits=0, elapsed=0)
        check(identical.expect, status(), env)
        self.assertRaises(Violation, check, identical.expect, status(elapsed=101), env)
        last = wait.metrics(waits=6, timeouts=2, inherited=1, impossible=1)
        check(last.expect, status(13, 566, 7, 2, 3), env)
        for values in ((12, 566, 7, 2, 3), (13, 80, 7, 2, 3), (13, 566, 8, 2, 3),
                       (13, 566, 7, 3, 3), (13, 566, 7, 2, 4)):
            self.assertRaises(Violation, check, last.expect, status(*values), env)
        wrong = status(13, 566, 7, 2, 3)
        wrong["metrics"]["getLastError"]["default"]["unsatisfiable"] = 3
        self.assertRaises(Violation, check, last.expect, wrong, env)

    def test_inherited_timeout_differs_from_impossible_number_of_replicas(self):
        docs = list(wait.metric_operations())
        writes = {s.request["documents"][0]["_id"]: s for s in docs if "wait.counted" in s.rules}
        for key in (5, 6, 7, 8):
            error = writes[key].expect.fields["writeConcernError"].fields
            self.assertEqual(error["code"].value, 64 if key < 7 else 100)
            self.assertEqual("writeConcern" in writes[key].request, key % 2 == 1)
            info = error["errInfo"].fields["writeConcern"].fields
            self.assertEqual(info["provenance"], "customDefault" if key % 2 == 0 else "clientSupplied")
            self.assertEqual(info["w"].value, 2 if key < 7 else 4)
        self.assertEqual(writes[5].before, wait.controls(True))
        self.assertEqual(docs[-1].expect.fields["cursor"].fields["firstBatch"],
                         [{"_id": n} for n in (1, 3, 4, 5, 6, 7, 8)])

    def test_polling_changes_are_limited_to_idle_secondaries(self):
        plan = wait.history()
        controls = [s for s in plan.steps if getattr(s, "before", ())]
        self.assertEqual(controls[0].before, wait.polling(True))
        self.assertEqual(controls[-1].before, wait.polling(False))
        self.assertTrue(all(s.via in ("left", "right") for step in controls for s in step.before))
        self.assertEqual({s.wait_ms for step in controls for s in step.before
                          if s.request["configureFailPoint"] == wait.POLL}, {0})

    def test_tag_configuration_follows_the_roles_not_host_number(self):
        from mongo80.terms import resolve

        roles = {"primary": 2, "left": 0, "right": 1}
        env = voters.bindings(["a", "b", "c"], roles)
        before, change, _, current, *hellos = wait.configure_regions()
        env["modeRevision"] = 4
        config = resolve(change.request["replSetReconfig"], env)
        self.assertEqual(config["version"], 5)
        members = config["members"]
        self.assertEqual([(m["_id"], m["host"], m["tags"]["region"]) for m in members],
                         [(2, "c", "us"), (0, "a", "us"), (1, "b", "eu")])
        self.assertEqual(config["settings"], {"getLastErrorModes": {"multiRegion": {"region": 2}},
                                               "chainingAllowed": False})
        reply = {"ok": 1, "config": config, "commitmentStatus": True}
        check(current.expect, reply, env)
        for wrong in ({"version": 4}, {"members": [*members[:2], members[0]]},
                      {"settings": dict(config["settings"], chainingAllowed=True)}):
            with self.assertRaises(Violation):
                check(current.expect, dict(reply, config={**config, **wrong}), env)
        self.assertNotEqual(before.expect, current.expect)
        for s, m in zip(hellos, members, strict=True):
            self.assertEqual(env[s.via], m["host"])
            self.assertEqual(s.expect.fields["tags"], m["tags"])
            self.assertIn("tags", s.pending.absent)

    def test_a_region_is_not_the_number_of_voters(self):
        steps = list(wait.tagged_operations())
        writes = {s.request["documents"][0]["_id"]: s for s in steps if "region.insert" in s.rules}
        self.assertEqual(set(writes), set(range(1, 14)))
        for key in (8, 11):
            self.assertEqual(writes[key].request["writeConcern"]["w"], 2)
            self.assertIn("writeConcernError", writes[key].expect.absent)
        self.assertEqual([(key, s.before) for key, s in writes.items() if s.before],
                         [(8, (wait.controls(True)[1],)), (12, (wait.controls(False)[1],))])
        for key, source in ((9, "clientSupplied"), (10, "customDefault")):
            self.assertEqual("writeConcern" in writes[key].request, key == 9)
            error = writes[key].expect.fields["writeConcernError"].fields
            self.assertEqual(error["code"].value, 64)
            setting = error["errInfo"].fields["writeConcern"].fields
            self.assertEqual((setting["w"], setting["provenance"]), ("multiRegion", source))
        for key in (4, 5):
            self.assertEqual(writes[key].expect.fields["writeConcernError"].fields["code"].value, 79)
        self.assertEqual(writes[3].expect.fields["code"].value, 9)
        settings = [s.expect.fields["defaultWriteConcern"].fields["w"] for s in steps if "region.get" in s.rules]
        self.assertEqual([getattr(w, "value", w) for w in settings], ["majority", 1, 1, 1, 1, "multiRegion", 1])

    def test_each_follower_has_a_specific_snapshot_during_the_pause(self):
        reads = [s for s in wait.tagged_operations() if "region.rows" in s.rules]
        self.assertEqual([s.via for s in reads], ["right", "left", "right", *voters.ROLES])
        self.assertEqual(reads[0], reads[2])
        for step, limit in zip(reads, (7, 11, 7, 13, 13, 13), strict=True):
            rows = [{"_id": n} for n in range(1, limit + 1) if n != 3]
            self.assertEqual(step.expect.fields["cursor"].fields["firstBatch"], rows)
            self.assertEqual("$readPreference" in step.request, step.via != "primary")
            self.assertEqual(step.request["readConcern"]["afterClusterTime"].name,
                             {7: "beforeRegionPause", 11: "localRegionOnly", 13: "restoredRegion"}[limit])

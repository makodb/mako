from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
from mongo80 import replica, reshard_recovery as recovery, voters
from mongo80.terms import Binary, Long, Violation, check, resolve
import run
import voter_target


class Recovery(unittest.TestCase):
    def test_exact_owned_group(self):
        plan, = group = run.selected(recovery.SUITE, None)
        self.assertEqual(plan, recovery.history())
        self.assertNotIn(plan, contract.compile_plans("all"))
        self.assertEqual(list(run.deployments(group)), [(replica.VOTERS, group)])
        self.assertTrue(voter_target.recovery_selection(group))
        for backend in ("memory", "durable"):
            self.assertRaises(ValueError, voter_target.deployment, backend, None, None, group)
        self.assertRaises(ValueError, voter_target.recovery_selection, [voters.bootstrap(), plan])
        i = next(i for i, s in enumerate(plan.steps) if type(s) is recovery.Controlled)
        arm = plan.steps[i]
        for changed in (replace(arm, via="primary"), replace(arm, before=arm.before[:1]),
                        replace(arm, before=(replace(arm.before[0], via="right"), *arm.before[1:]))):
            forged = replace(plan, steps=(*plan.steps[:i], changed, *plan.steps[i + 1:]))
            self.assertRaises(ValueError, voter_target.recovery_selection, [forged])
            self.assertRaises(ValueError, contract.validate, [forged], contract.rulebook())

    def test_focus_on_failed_recipient_through_election(self):
        steps = recovery.history().steps
        cfg = resolve(steps[0].request, voters.bindings(["p", "s", "t"]))["replSetInitiate"]
        self.assertIs(cfg["configsvr"], True)
        self.assertEqual([m["host"] for m in cfg["members"]], ["p", "s", "t"])
        changes = [(i, s) for i, s in enumerate(steps) if type(s) is recovery.Controlled]
        (first, arm), (middle, observed), (last, release) = changes
        index, action = next((i, s) for i, s in enumerate(steps) if s.start_before)
        self.assertEqual(index - action.start_before, first)
        self.assertEqual((arm.via, action.via), ("router", "router"))
        self.assertEqual([s.command for s in steps[middle + 1:last]],
                         ["replSetStepDown", "hello", "hello", "hello",
                          "replSetGetStatus", "replSetGetStatus", "replSetGetStatus"])
        self.assertEqual(observed.before, (recovery.reached(),))
        for activate, deactivate in zip(arm.before, reversed(release.before), strict=True):
            self.assertEqual(activate.via, "primary")
            self.assertEqual(activate, recovery.configure(activate.request["configureFailPoint"], True))
            self.assertEqual(deactivate, recovery.configure(activate.request["configureFailPoint"], False))
        self.assertTrue(all(s.command == "find" for s in steps if s.request["$db"] == "config"))
        retry, = (s for s in steps if "recover.retry" in s.rules)
        self.assertEqual(retry.request, action.request)
        for step in (action, retry):
            check(step.expect, {"ok": 0, "code": 1, "errmsg": "donor failure"}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 0, "code": 341, "errmsg": "participant abort"}, {})

    def test_direct_recipient_evidence_and_final_empty_collections(self):
        failed = recovery.failed("x.y")
        def reply(rows):
            return {"ok": 1, "cursor": {"ns": "config." + failed.request["find"],
                                        "firstBatch": rows, "id": Long(0)}}
        state = {"state": "done", "abortReason": {"code": 341}}
        row = {"ns": "x.y", "mutableState": state}
        check(failed.expect, reply([row]), {})
        for batch in ([], [row, row], [{**row, "ns": "other"}],
                      [{**row, "mutableState": {"state": "done"}}],
                      [{**row, "mutableState": {**state, "abortReason": {"code": 1}}}],
                      [{**row, "mutableState": {**state, "state": "cloning"}}]):
            with self.assertRaises(Violation):
                check(failed.expect, reply(batch), {})
        for step in recovery.history().steps:
            if "recover.local" in step.rules:
                ns = "config." + step.request["find"]
                response = {"ok": 1, "cursor": {"ns": ns, "id": Long(0), "firstBatch": []}}
                check(step.expect, response, {})
                response["cursor"]["firstBatch"].append({"ns": failed.request["filter"]["ns"]})
                with self.assertRaises(Violation):
                    check(step.expect, response, {})

    def test_cleanup_must_preserve_shard_key_and_collection_identity(self):
        steps = [s for s in recovery.history().steps if "recover.done" in s.rules
                 and s.request["find"] == "collections"]
        uid = Binary(bytes(range(16)), 4)
        env = {"current": uid}
        row = {"uuid": uid, "key": {"code": 1}}
        for step in steps:
            def verify(row):
                check(step.expect, {"ok": 1, "cursor": {"ns": "config.collections",
                                                        "id": Long(0), "firstBatch": [row]}}, env)
            verify(row)
            for delta in ({"key": {"v": 1}}, {"uuid": Binary(bytes(16), 4)},
                          {"reshardingFields": {}}, {"allowMigrations": False}):
                with self.assertRaises(Violation):
                    verify({**row, **delta})

    def test_manual_cleanup_separate_from_automatic_removal(self):
        plan = recovery.history()
        i, = [i for i, s in enumerate(plan.steps) if s.command == "cleanupReshardCollection"]
        actual = plan.steps[i]
        retry = next(s for s in plan.steps if "recover.retry" in s.rules)
        self.assertEqual(actual.via, "router")
        self.assertEqual(actual.request, {"cleanupReshardCollection": retry.request["reshardCollection"],
                                          "$db": "admin"})
        self.assertEqual([s.command for s in plan.steps[i - 6:i]],
                         ["find", "find", "find", "find", "listCollections", "find"])
        self.assertEqual(plan.steps[i - 6:i], plan.steps[i + 1:i + 7])
        self.assertTrue(run.independent_tail(plan, i + 1))
        changed = replace(plan, steps=plan.steps[:-1])
        self.assertFalse(run.independent_tail(changed, i + 1))
        self.assertFalse(run.independent_tail(plan, i))

    def test_control_always_uses_the_original_member_after_role_change(self):
        with patch("voter_target.targets.available_port", side_effect=range(21000, 21006)):
            group = voter_target.RecoveryGroup("mongodb", None, None)
        group.roles = {"primary": 2, "left": 0, "right": 1}
        with patch("voter_target.wire.connect") as connect, patch("voter_target.wire.observe", return_value={"ok": 1}):
            group.fixture(recovery.configure(recovery.DONOR, True))
            self.assertEqual(group.armed, {recovery.DONOR})
            group.close()
            self.assertFalse(group.armed)
            self.assertEqual([call.args for call in connect.call_args_list], [(21002,), (21002,)])
